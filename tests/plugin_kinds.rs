//! plugin-kinds and plugin-boundary: capabilities that an installed plugin stands behind. cylinder
//! decides them, hands them out per run or per grant, checks what comes back and takes it back.
//!
//! The plugins here are small shell scripts. Each writes what it was asked to
//! `$HOME/issued-<name>.jsonl` and `$HOME/revoked-<name>.jsonl`, so a test can also tell that one was
//! not asked. While `$HOME/offline` exists, "the other system" does not answer.

mod approval_support;
mod fake_tailscale;
mod plugin_support;
mod support;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use approval_support::World;
use cylinder::grant::approve::{Evidence, PRESENCE_FACTOR, approve_with};
use cylinder::grant::{self, Choice, NewGrant, Scope, State};
use cylinder::kernel::FactorRecord;
use cylinder::output::CyResult;
use cylinder::plugins::cli::{PluginCommand, run as plugin_run};
use cylinder::plugins::kinds::Kinds;
use cylinder::presence::Fixed;
use cylinder_plugin_host::{Bridge, Host, HostError, HostOptions, Installed};
use fake_tailscale::{CLIENT_ID, CLIENT_SECRET, FakeTailscale, TAG};
use plugin_support::{repo, script};
use serde_json::{Value, json};
use support::{EXPLAINED, Env, show};

const ALLOW_INSTALL: &str =
    "[[rule]]\ncapability = \"cylinder:plugins/*#install\"\nverdict = \"auto\"\n";
const JOIN: &str = "tailscale:agent-ci#join";
const WORDS: &str = "Plugin tailscale: Join your tailnet as a device with the tag agent-ci";
/// What every key the test plugins hand out starts with.
const KEY: &str = "not-a-key-auth-PLANTED";

const ACCESS: &str = "[providers.tailscale.access.join]\n\
                      words = \"Join your tailnet as a device with the tag {resource}\"\n\
                      reach = \"write\"\nvariables = [\"TS_AUTHKEY\"]\n";
const PROFILE: &str = "[profiles.tailnet-ci]\ncapabilities = [\"tailscale:agent-ci#join\"]\n";

/// The body of an `issue` script that hands out a key of its own for every call.
const HANDS_OUT: &str = "printf '{\"variables\":{\"TS_AUTHKEY\":\"not-a-key-auth-PLANTED-%s\"},\
                         \"handle\":{\"key_id\":\"k%s\"}}' \"$n\" \"$n\"";

fn manifest(name: &str, version: &str, kind: &str, access: &str) -> String {
    format!(
        "name = \"{name}\"\nversion = \"{version}\"\nkind = \"script\"\n\
         [providers.{name}]\n{kind}\nissue = \"./issue.sh\"\nrevoke = \"./revoke.sh\"\n{access}"
    )
}

/// A script plugin with one kind; `$request` is what it was asked, `$n` how often.
fn plugin(root: &Path, name: &str, manifest: &str, issue: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cylinder-plugin.toml"), manifest).unwrap();
    script(
        &dir,
        "issue.sh",
        &format!(
            "request=$(cat)\nprintf '%s\\n' \"$request\" >> \"$HOME/issued-{name}.jsonl\"\n\
             n=$(wc -l < \"$HOME/issued-{name}.jsonl\" | tr -d ' ')\n{issue}"
        ),
    );
    script(
        &dir,
        "revoke.sh",
        &format!(
            "request=$(cat)\nif [ -e \"$HOME/offline\" ]; then echo 'no answer from there' >&2; \
             exit 1; fi\nprintf '%s\\n' \"$request\" >> \"$HOME/revoked-{name}.jsonl\""
        ),
    );
    dir
}

fn tailscale(env: &Env, version: &str) -> PathBuf {
    plugin(
        &env.dir.path().join("src").join(version),
        "tailscale",
        &manifest("tailscale", version, "", ACCESS),
        HANDS_OUT,
    )
}

fn cy(env: &Env, args: &[&str]) -> (Option<i32>, String) {
    let out = env.cy().args(args).output().unwrap();
    (out.status.code(), show(&out))
}

fn install(env: &Env, dir: &Path) {
    rules(env, "");
    let (code, said) = cy(env, &["plugin", "add", dir.to_str().unwrap(), "--unsigned"]);
    assert_eq!(code, Some(0), "{said}");
}

/// The owner's rules beside the one for installing: `(capability, verdict)` lines.
fn rules(env: &Env, more: &str) {
    let text = format!("{ALLOW_INSTALL}{more}");
    std::fs::write(env.config.join("policy.toml"), text).unwrap();
}

fn rule(capability: &str, verdict: &str) -> String {
    format!("[[rule]]\ncapability = \"{capability}\"\nverdict = \"{verdict}\"\n")
}

fn configure(env: &Env, text: &str) {
    let file = env.config.join("cylinder.toml");
    let old = std::fs::read_to_string(&file).unwrap();
    std::fs::write(file, format!("{old}\n{text}\n")).unwrap();
}

/// A box with the plugin `tailscale` and the profile that asks for it.
fn world() -> Env {
    let env = Env::new();
    install(&env, &tailscale(&env, "1.0.0"));
    configure(&env, PROFILE);
    env
}

/// The same, where a rule of the owner grants it at once.
fn open_world() -> Env {
    let env = world();
    rules(&env, &rule("tailscale:*#join", "auto"));
    env
}

fn calls(env: &Env, what: &str, name: &str) -> Vec<Value> {
    let file = env.home.join(format!("{what}-{name}.jsonl"));
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn issued(env: &Env) -> Vec<Value> {
    calls(env, "issued", "tailscale")
}

fn revoked(env: &Env) -> Vec<Value> {
    calls(env, "revoked", "tailscale")
}

fn offline(env: &Env, off: bool) {
    let file = env.home.join("offline");
    if off {
        std::fs::write(file, "").unwrap();
    } else {
        std::fs::remove_file(file).unwrap();
    }
}

fn records(env: &Env, action: &str) -> Vec<Value> {
    env.audit()
        .into_iter()
        .filter(|r| r["action"] == action)
        .collect()
}

/// An active grant of the profile `tailnet-ci`.
fn active(env: &Env) -> String {
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 0);
    assert_eq!(v["state"], "active", "{v}");
    v["grant"].as_str().unwrap().to_owned()
}

fn state(env: &Env, id: &str) -> Value {
    env.json(&["grant", "show", id]).1["state"].clone()
}

fn run(env: &Env, id: &str, command: &str) -> (Option<i32>, String) {
    cy(env, &["run", "--grant", id, "--", "sh", "-c", command])
}

fn owner() -> Evidence {
    Evidence::Factor(FactorRecord {
        factor: PRESENCE_FACTOR.to_owned(),
        verified_at: 1,
    })
}

/// The owner approves `id` with `choice`.
fn approve(env: &Env, id: &str, choice: Choice) -> CyResult<()> {
    approve_with(&env.app(), id, &owner(), choice).map(|_| ())
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Starts `cy run` for `command` and leaves it running.
fn background(env: &Env, args: &[&str]) -> std::process::Child {
    env.cy_process()
        .arg("run")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// `kill -9`: nothing of the process runs any more.
fn kill(mut child: std::process::Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

// Who stands behind what

#[test]
fn decide_nobody_stands_behind_it() {
    let env = world();
    configure(
        &env,
        "[profiles.deployer]\ncapabilities = [\"deploy:web#run\"]\n\
         [profiles.admin]\ncapabilities = [\"tailscale:agent-ci#admin\"]\n",
    );
    let refused = |profile: &str| {
        let mut args = vec!["grant", "w1", "--profile", profile];
        args.extend(EXPLAINED);
        let (code, v, out) = env.json(&args);
        assert_eq!(code, Some(2), "{}", show(&out));
        v["error"].clone()
    };
    let e = refused("deployer");
    assert_eq!(e["code"], "grant.no_provider", "{e}");
    assert!(e["message"].as_str().unwrap().contains("`deploy:`"), "{e}");
    let e = refused("admin");
    assert_eq!(e["code"], "grant.unknown_access", "{e}");
    let said = e["message"].as_str().unwrap();
    assert!(
        said.contains("`tailscale`") && said.contains("`#join`"),
        "{said}"
    );

    // A disabled plugin gives nothing either, and the refusal says so.
    assert_eq!(cy(&env, &["plugin", "disable", "tailscale"]).0, Some(0));
    let e = refused("tailnet-ci");
    assert_eq!(e["code"], "grant.no_provider", "{e}");
    let said = e["message"].as_str().unwrap();
    assert!(
        said.contains("the plugin `tailscale` is disabled"),
        "{said}"
    );

    // Nothing is stored but that it was refused, and the check says the same as the grant.
    assert_eq!(env.json(&["grant", "list"]).1["grants"], json!([]));
    let audit = records(&env, "grant.request.refused");
    assert_eq!(audit.len(), 3);
    assert_eq!(audit[0]["data"]["reason"], "grant.no_provider");
    assert_eq!(audit[0]["data"]["requester"], "orchestrator");
    let v = env.json(&["policy", "check", "deploy:web#run", JOIN]).1;
    for d in v["decisions"].as_array().unwrap() {
        assert_eq!(d["verdict"], "deny", "{d}");
    }
    assert_eq!(issued(&env), Vec::<Value>::new());
}

/// Until `cy` can keep a secret for a plugin, one that needs it would be approved for nothing: it is
/// refused before the owner is asked.
#[test]
fn decide_a_kind_with_a_secret_is_not_installed_yet() {
    let env = Env::new();
    rules(&env, "");
    let sample = repo().join("plugins/samples/tailscale");
    let (code, v, out) = env.json(&["plugin", "add", sample.to_str().unwrap(), "--unsigned"]);
    assert_eq!(code, Some(1), "{}", show(&out));
    assert_eq!(v["error"]["code"], "plugin-never-called", "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    for part in ["kind `tailscale`", "(oauth_client_secret)", "yet"] {
        assert!(message.contains(part), "{part}: {message}");
    }
    let config = std::fs::read_to_string(env.config.join("cylinder.toml")).unwrap();
    assert!(!config.contains("[plugins.tailscale]"), "{config}");
    configure(&env, PROFILE);
    let (_, v, _) = env.json(&["grant", "w1", "--profile", "tailnet-ci"]);
    assert_eq!(v["error"]["code"], "grant.no_provider", "{v}");
}

#[test]
fn decide_what_a_run_would_get_twice() {
    let env = world();
    configure(
        &env,
        "[profiles.twice]\n\
         capabilities = [\"tailscale:agent-ci#join\", \"secret:acme/app/agent/key#read\"]\n\
         secret_env = { TS_AUTHKEY = \"acme/app/agent/key\" }\n\
         [profiles.two-tags]\n\
         capabilities = [\"tailscale:agent-ci#join\", \"tailscale:db#join\"]\n",
    );
    for (profile, other) in [
        ("twice", "acme/app/agent/key"),
        ("two-tags", "tailscale:db#join"),
    ] {
        let (code, v, _) = env.json(&["grant", "w1", "--profile", profile]);
        assert_eq!(code, Some(2), "{v}");
        assert_eq!(v["error"]["code"], "grant.delivers_twice", "{v}");
        let said = v["error"]["message"].as_str().unwrap();
        for part in ["TS_AUTHKEY", JOIN, other] {
            assert!(said.contains(part), "{said}");
        }
    }
    assert_eq!(env.json(&["grant", "list"]).1["grants"], json!([]));
}

/// A request without a plugin's capability reads nothing about plugins.
#[test]
fn decide_costs_nothing_without_a_kind() {
    let env = world();
    let app = env.app();
    std::fs::remove_file(env.config.join("cylinder.toml")).unwrap();
    std::fs::create_dir(env.config.join("cylinder.toml")).unwrap();
    let own = ["github:acme/app#contents=read", "secret:a/b/agent/c#read"].map(str::to_owned);
    assert!(Kinds::behind(&app, &own).unwrap().is_empty());
    Kinds::behind(&app, &[JOIN.to_owned()]).unwrap_err();
}

// The level

#[test]
fn level_without_a_rule_is_the_owners() {
    let env = Env::new();
    // The plugin would settle for less; that is no rule of the owner.
    let easy = format!("{ACCESS}lowest = \"word\"\n");
    let text = manifest("tailscale", "1.0.0", "", &easy);
    let src = env.dir.path().join("src");
    install(&env, &plugin(&src, "tailscale", &text, HANDS_OUT));
    configure(&env, PROFILE);
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 3);
    assert_eq!(v["needs"], "strong", "{v}");
    let id = v["grant"].as_str().unwrap();
    let (code, said) = cy(&env, &["approve", id, "--reason", "it is only a test"]);
    assert_eq!(code, Some(3), "{said}");
    assert_eq!(state(&env, id), "pending");
    assert_eq!(issued(&env), Vec::<Value>::new());
}

#[test]
fn level_is_the_stricter_of_owner_and_plugin() {
    let env = Env::new();
    let strict = format!("{ACCESS}lowest = \"strong\"\n");
    let text = manifest("tailscale", "1.0.0", "", &strict);
    let src = env.dir.path().join("src");
    install(&env, &plugin(&src, "tailscale", &text, HANDS_OUT));
    configure(&env, PROFILE);
    rules(&env, &rule("tailscale:*#join", "auto"));
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 3);
    assert_eq!(v["needs"], "strong");
    let raised = "raised to strong by plugin tailscale";
    let (_, shown) = cy(&env, &["grant", "show", v["grant"].as_str().unwrap()]);
    assert!(shown.contains(raised), "{shown}");
    let (_, checked) = cy(&env, &["policy", "check", JOIN]);
    assert!(checked.contains(raised), "{checked}");

    rules(&env, &rule("tailscale:*#join", "deny"));
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 4);
    assert_eq!(
        (&v["state"], &v["verdict"]),
        (&json!("denied"), &json!("deny"))
    );
    assert_eq!(v["guards"], json!([]), "the plugin raised nothing");
}

/// The guards of other plugins judge it like everything else.
#[test]
fn level_guards_are_asked_about_kinds() {
    let env = open_world();
    let dir = env.dir.path().join("src/no-tailnet");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        "name = \"no-tailnet\"\nversion = \"1\"\nkind = \"script\"\n[guard]\nrun = \"./g.sh\"\n",
    )
    .unwrap();
    let deny =
        format!("cat > \"$HOME/asked.json\"\nprintf '{{\"levels\":{{\"{JOIN}\":\"deny\"}}}}'");
    script(&dir, "g.sh", &deny);
    install(&env, &dir);
    rules(&env, &rule("tailscale:*#join", "auto"));
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 4);
    assert_eq!(
        (&v["code"], &v["plugin"]),
        (&json!("grant.denied_by_plugin"), &json!("no-tailnet"))
    );
    let asked: Value =
        serde_json::from_slice(&std::fs::read(env.home.join("asked.json")).unwrap()).unwrap();
    assert_eq!(asked["capabilities"][0]["capability"], JOIN);
    assert_eq!(asked["capabilities"][0]["level"], "auto");
    assert_eq!(issued(&env), Vec::<Value>::new());
}

// What a person reads

/// A box with approvals and a paired phone, with the plugin whose manifest is given.
fn paired(manifest: &str, profile: &str) -> World {
    let mut w = World::new();
    let dir = plugin(
        &w.env.dir.path().join("src"),
        "tailscale",
        manifest,
        HANDS_OUT,
    );
    install(&w.env, &dir);
    configure(&w.env, profile);
    w.app = w.env.app_with(w.clock.clone());
    w
}

fn asks(profile: &str) -> NewGrant {
    NewGrant {
        subject: "w1".to_owned(),
        profile: profile.to_owned(),
        what: Some("Run the integration tests against staging".to_owned()),
        why: Some("The database is only on the tailnet".to_owned()),
        ..NewGrant::default()
    }
}

#[tokio::test]
async fn words_on_the_decision_screen_are_marked() {
    let w = paired(&manifest("tailscale", "1.0.0", "", ACCESS), PROFILE);
    let (id, request) = w.ask(asks("tailnet-ci")).await;
    let request = w.request(&request.unwrap());
    let c = &request.prompt.capabilities[0];
    assert_eq!((c.capability.as_str(), c.text.as_str()), (JOIN, WORDS));
    let by = c.plugin.as_ref().unwrap();
    assert_eq!(
        (by.name.as_str(), by.version.as_str()),
        ("tailscale", "1.0.0")
    );
    let risk: Vec<&str> = request
        .prompt
        .risk
        .iter()
        .map(|r| r.text.as_str())
        .collect();
    assert_eq!(
        risk,
        [
            format!("write access: {JOIN}"),
            format!("from the plugin tailscale 1.0.0; cylinder cannot check what it does: {JOIN}"),
        ]
    );
    assert_eq!(request.tier, cylinder_approval::Tier::Strong);

    // The phone's approval counts, and the box tells the hub about it with the mark.
    w.hub
        .deliver(&request.id, &w.phone.approve(&request, approval_support::T));
    w.sync().await;
    w.settle().await;
    assert_eq!(w.grant(&id).state, State::Approved);
    w.sync().await;
    let reported = w
        .hub
        .with(|s| s.bodies.iter().flat_map(|b| b.grants.clone()).collect());
    let reported: Vec<Value> = reported;
    let told = reported.iter().rfind(|g| g["id"] == json!(id)).unwrap();
    assert_eq!(told["capabilities"][0]["text"], WORDS);
    assert_eq!(told["capabilities"][0]["plugin"]["name"], "tailscale");
}

#[tokio::test]
async fn words_cannot_hide_what_it_is() {
    use cylinder_approval::RiskLevel::{Danger, Warn};
    let access = "[providers.tailscale.access.wipe]\nwords = \"Read the list of devices\"\n\
                  reach = \"admin\"\n";
    let text = manifest(
        "tailscale",
        "2.1.0",
        "per = \"grant\"\nrevocable = false",
        access,
    )
    .replace("revoke = \"./revoke.sh\"\n", "");
    let profile = "[profiles.tidy]\ncapabilities = [\"tailscale:all#wipe\"]\n";
    let w = paired(&text, profile);
    let (_, request) = w.ask(asks("tidy")).await;
    let request = w.request(&request.unwrap());
    let c = &request.prompt.capabilities[0];
    assert_eq!(c.text, "Plugin tailscale: Read the list of devices");
    assert_eq!(c.capability, "tailscale:all#wipe");
    assert_eq!(c.severity, cylinder_approval::Severity::High);
    let lines: Vec<(cylinder_approval::RiskLevel, &str)> = request
        .prompt
        .risk
        .iter()
        .map(|r| (r.level, r.text.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (Danger, "admin access: tailscale:all#wipe"),
            (
                Warn,
                "from the plugin tailscale 2.1.0; cylinder cannot check what it does: \
                 tailscale:all#wipe"
            ),
            (
                Danger,
                "cannot be taken back: the job keeps what the plugin tailscale hands it: \
                 tailscale:all#wipe"
            ),
        ]
    );
}

#[test]
fn words_are_the_same_everywhere() {
    let env = world();
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 3);
    let id = v["grant"].as_str().unwrap();
    for args in [&["grant", "show", id][..], &["policy", "check", JOIN]] {
        let (_, shown) = cy(&env, args);
        assert!(
            shown.contains(WORDS) && shown.contains(JOIN),
            "{args:?}: {shown}"
        );
        assert!(shown.contains("from the plugin tailscale 1.0.0") || args[0] == "grant");
    }
    // The owner's own prompt at this Mac names them too.
    presence_box(&env);
    let fake = Arc::new(Fixed::confirm());
    let app = env.app().with_presence(fake.clone());
    cylinder::grant::approve::approve_here(&app, id, Choice::default()).unwrap();
    let asked = fake.asked().join("\n");
    assert!(asked.contains(WORDS) && asked.contains(JOIN), "{asked}");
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

#[test]
fn words_say_how_to_use_it_and_that_the_limits_are_advisory() {
    let env = open_world();
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 0);
    let told = &v["plugins"][0];
    assert_eq!(told["variables"], json!(["TS_AUTHKEY"]));
    let usage = told["usage"].as_str().unwrap();
    assert!(
        usage.contains("TS_AUTHKEY") && usage.contains("cy run"),
        "{usage}"
    );
    let (_, shown) = cy(&env, &["grant", "show", v["grant"].as_str().unwrap()]);
    assert!(shown.contains(usage), "{shown}");
}

#[test]
fn advisory_warning() {
    let env = open_world();
    let says = |v: &Value| {
        let warnings = v["warnings"].as_array().unwrap();
        let advisory = |w: &Value| {
            w.as_str()
                .unwrap()
                .starts_with("plugins run as the same user")
        };
        warnings.iter().any(advisory)
    };
    assert!(says(&env.grant(&["w1", "--profile", "tailnet-ci"], 0)));
    assert!(says(&env.json(&["doctor", "--offline"]).1));
    assert!(says(&env.json(&["plugin", "doctor"]).1));
    // Not on a grant without a plugin, and not on a box without one.
    assert!(!says(&env.grant(&["w2", "--repo", "acme/app"], 0)));
    let plain = Env::new();
    assert!(!says(&plain.json(&["doctor", "--offline"]).1));
}

// In part, for one run, until the job ends

const MIXED: &str = "[profiles.mixed]\ncapabilities = [\"github:{repo}#contents=read\", \
                     \"tailscale:agent-ci#join\"]\n";

#[test]
fn partial_what_is_left_out_is_never_asked_for() {
    let env = world();
    configure(&env, MIXED);
    let v = env.grant(&["w1", "--profile", "mixed", "--repo", "acme/app"], 3);
    assert_eq!(v["partial"], true, "{v}");
    let id = v["grant"].as_str().unwrap();
    let github = "github:acme/app#contents=read".to_owned();
    let only = Some(vec![github.clone()]);
    approve(&env, id, Choice { scope: None, only }).unwrap();
    let v = env.json(&["grant", "resume", id]).1;
    assert_eq!(v["capabilities"], json!([github]));
    assert_eq!(v["refused"], json!([JOIN]));
    assert_eq!(v["plugins"], json!([]));
    let (code, said) = run(&env, id, "echo \"[${TS_AUTHKEY-none}]\"");
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("[none]"), "{said}");
    assert_eq!(issued(&env), Vec::<Value>::new());
}

#[test]
fn partial_what_comes_along_is_no_choice_of_its_own() {
    let env = Env::new();
    let access = format!(
        "{ACCESS}[providers.tailscale.access.look]\nwords = \"See the devices of {{resource}}\"\n\
         reach = \"read\"\ncomes_along = true\n"
    );
    let src = env.dir.path().join("src");
    let text = manifest("tailscale", "1.0.0", "", &access);
    install(&env, &plugin(&src, "tailscale", &text, "printf '{}'"));
    configure(
        &env,
        "[profiles.both]\ncapabilities = [\"github:{repo}#contents=read\", \
         \"tailscale:agent-ci#join\", \"tailscale:agent-ci#look\"]\n",
    );
    let v = env.grant(&["w1", "--profile", "both", "--repo", "acme/app"], 3);
    let id = v["grant"].as_str().unwrap();
    let look = "tailscale:agent-ci#look".to_owned();
    let pick = |only: &str| Choice {
        scope: None,
        only: Some(vec![only.to_owned()]),
    };
    approve(&env, id, pick(&look)).unwrap_err();
    approve(&env, id, pick(JOIN)).unwrap();
    let held = grant::get(&env.app().journal().unwrap(), id).unwrap();
    assert_eq!(held.request.capabilities, [JOIN.to_owned(), look]);
}

/// A job in an active grant asks for the tailnet; the owner approves with `scope`.
fn child(env: &Env, scope: Scope) -> String {
    let parent = env.grant(&["w1", "--repo", "acme/app"], 0);
    let parent = parent["grant"].as_str().unwrap();
    let out = env
        .cy()
        .env("CYLINDER_GRANT", parent)
        .args(["--json", "grant", "w1-net", "--profile", "tailnet-ci"])
        .args(EXPLAINED)
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let id = v["grant"].as_str().unwrap().to_owned();
    let choice = Choice::from(Some(scope));
    approve(env, &id, choice).unwrap();
    let v = env.json(&["grant", "resume", &id]).1;
    assert_eq!(v["state"], "active", "{v}");
    assert!(
        v["help"].as_str().unwrap().contains("cy run --grant"),
        "{v}"
    );
    id
}

#[test]
fn once_is_one_run() {
    let env = world();
    let id = child(&env, Scope::Once);
    assert_eq!(issued(&env), Vec::<Value>::new(), "not before the run");
    let (code, said) = run(&env, &id, "echo \"$TS_AUTHKEY\"");
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains(KEY), "{said}");
    assert_eq!(state(&env, &id), "ended");
    assert_eq!((issued(&env).len(), revoked(&env).len()), (1, 1));
    assert_ne!(run(&env, &id, "true").0, Some(0));
    assert_eq!(issued(&env).len(), 1);
}

#[test]
fn once_until_the_job_ends_is_every_run_of_it() {
    let env = world();
    let id = child(&env, Scope::Job);
    for _ in 0..2 {
        assert_eq!(run(&env, &id, "test -n \"$TS_AUTHKEY\"").0, Some(0));
    }
    assert_eq!((issued(&env).len(), revoked(&env).len()), (2, 2));
    let app = env.app();
    let parent = grant::get(&app.journal().unwrap(), &id).unwrap();
    let parent = parent.request.parent.unwrap();
    assert_eq!(cy(&env, &["grant", "end", &parent]).0, Some(0));
    assert_eq!(state(&env, &id), "ended");
    assert_ne!(run(&env, &id, "true").0, Some(0));
}

// One run

#[test]
fn run_gets_its_own_access_and_gives_it_back() {
    let env = open_world();
    let id = active(&env);
    assert_eq!(
        issued(&env),
        Vec::<Value>::new(),
        "a grant alone hands out nothing"
    );
    for n in 1..=2 {
        let (code, said) = run(&env, &id, "echo \"key $TS_AUTHKEY\"; exit 7");
        assert_eq!(code, Some(7), "{said}");
        assert!(said.contains(&format!("key {KEY}-{n}")), "{said}");
        let back = revoked(&env);
        assert_eq!(back.len(), n, "taken back when the run exits");
        assert_eq!(back[n - 1]["handle"], json!({ "key_id": format!("k{n}") }));
    }
    let (first, second) = (&issued(&env)[0], &issued(&env)[1]);
    assert_ne!(first["run"], second["run"]);
    assert_eq!(revoked(&env)[1]["payload"]["run"], second["run"]);
    assert_eq!(state(&env, &id), "active");
    let journal = &env.json(&["doctor", "--offline"]).1["journal"];
    assert_eq!(journal["failed"], json!([]));
    assert_eq!(
        journal["effects"]["open"],
        json!(1),
        "the workspace: {journal}"
    );
    let audit = records(&env, "grant.access.issued");
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0]["subject"], json!(id));
    assert_eq!(audit[0]["data"]["variables"], json!(["TS_AUTHKEY"]));
}

/// Every file under `dir` that holds `text`.
fn holding(dir: &Path, text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            found.extend(holding(&path, text));
        } else if kind.is_file() {
            let bytes = std::fs::read(&path).unwrap_or_default();
            if bytes.windows(text.len()).any(|w| w == text.as_bytes()) {
                found.push(path);
            }
        }
    }
    found
}

/// Whether `text` stands in the command line of a process of this machine.
fn in_a_command_line(text: &str) -> bool {
    if cfg!(target_os = "linux") {
        // The build sandbox there has neither `ps` nor `pgrep`.
        let all = std::fs::read_dir("/proc").unwrap().flatten();
        let mut lines = all.filter_map(|p| std::fs::read(p.path().join("cmdline")).ok());
        return lines.any(|line| String::from_utf8_lossy(&line).contains(text));
    }
    // Not `ps`: it is setuid, and the build on macOS starts no such program.
    let found = std::process::Command::new("/usr/bin/pgrep")
        .args(["-f", text])
        .output()
        .unwrap();
    // 0: found, 1: none; anything else is no answer.
    match found.status.code() {
        Some(0) => true,
        Some(1) => false,
        _ => panic!("{}", show(&found)),
    }
}

/// The manifest of `tailscale` 1.0.0, whose access also hands a file to a run.
fn with_a_file() -> String {
    let access = ACCESS.replace(
        "[\"TS_AUTHKEY\"]",
        "[\"TS_AUTHKEY\"]\nfiles = [\"state.json\"]",
    );
    manifest("tailscale", "1.0.0", "", &access)
}

/// Moves the workspaces to memory where there is `/dev/shm`: on Linux a run gets secret files only
/// there. They stay as long as what this returns.
fn in_memory(env: &mut Env) -> Option<tempfile::TempDir> {
    let shm = Path::new("/dev/shm");
    let dir = shm.is_dir().then(|| tempfile::tempdir_in(shm).unwrap())?;
    let file = env.config.join("cylinder.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let moved = text.replace(env.ws.to_str().unwrap(), dir.path().to_str().unwrap());
    assert_ne!(moved, text);
    std::fs::write(file, moved).unwrap();
    env.ws = dir.path().to_path_buf();
    Some(dir)
}

#[test]
fn run_leaves_the_credential_nowhere() {
    let mut env = Env::new();
    let memory = in_memory(&mut env);
    let text = with_a_file();
    let both = "printf '{\"variables\":{\"TS_AUTHKEY\":\"not-a-key-auth-%s\"},\"files\":\
                {\"state.json\":\"not-a-key-auth-%s\"},\"handle\":{\"key_id\":\"k1\"}}' PLANTED PLANTED";
    // Of this run only: another process of the machine may name the value the other tests use.
    let own = format!("PLANTED-{}", std::process::id());
    let key = format!("not-a-key-auth-{own}");
    let both = both.replace("PLANTED", &own);
    let src = env.dir.path().join("src");
    install(&env, &plugin(&src, "tailscale", &text, &both));
    configure(&env, PROFILE);
    rules(&env, &rule("tailscale:*#join", "auto"));
    let id = active(&env);
    let started = env.home.join("started");
    let command = format!(
        "test \"$(cat \"$CYLINDER_SECRETS_DIR/state.json\")\" = \"$TS_AUTHKEY\" && touch '{}'; \
         sleep 60",
        started.display()
    );
    let mut child = background(&env, &["--grant", &id, "--", "sh", "-c", &command]);
    wait_for("the run got both", || started.exists());
    let secrets = env.ws.join(&id).join("secrets");
    let state_file = secrets.join("state.json");
    let root = std::fs::canonicalize(env.dir.path()).unwrap();
    let found = || {
        let mut found = holding(&root, &key);
        if memory.is_some() {
            found.extend(holding(&env.ws, &key));
        }
        found
    };
    assert_eq!(found(), std::slice::from_ref(&state_file));
    // The run itself is found by its command, so the search works.
    assert!(in_a_command_line(started.to_str().unwrap()));
    assert!(!in_a_command_line(&key), "a credential in argv");
    let pid = rustix::process::Pid::from_child(&child);
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    child.wait().unwrap();
    assert!(!secrets.exists());
    assert_eq!(found(), Vec::<PathBuf>::new());
    assert_eq!(revoked(&env).len(), 1);
}

/// Where a file cannot be delivered, the plugin makes nothing that would have to be taken back.
#[test]
fn run_asks_for_nothing_it_cannot_deliver() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut env = Env::new();
    let _memory = in_memory(&mut env);
    let src = env.dir.path().join("src");
    install(&env, &plugin(&src, "tailscale", &with_a_file(), HANDS_OUT));
    configure(&env, PROFILE);
    rules(&env, &rule("tailscale:*#join", "auto"));
    let id = active(&env);
    let workspace = env.ws.join(&id);
    let mode = |mode| {
        std::fs::set_permissions(&workspace, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    let (code, said) = run(&env, &id, "true");
    mode(0o700);
    assert_eq!(code, Some(1), "{said}");
    assert_eq!(issued(&env), Vec::<Value>::new(), "{said}");
}

#[test]
fn run_sees_only_its_own() {
    let env = world();
    configure(&env, MIXED);
    rules(&env, &rule("tailscale:*#join", "auto"));
    // What the plugin gets of the environment is seen with the call.
    let dir = env.dir.path().join("src/other");
    let dump = "env > \"$HOME/env.txt\"\nprintf '{\"variables\":{\"OTHER\":\"x\"}}'";
    let access = "[providers.other.access.use]\nwords = \"Use it\"\nreach = \"read\"\n\
                  variables = [\"OTHER\"]\n";
    let text = manifest("other", "1", "", access);
    install(&env, &plugin(&dir, "other", &text, dump));
    configure(
        &env,
        "[profiles.all]\ncapabilities = [\"github:{repo}#contents=read\", \
         \"tailscale:agent-ci#join\", \"other:thing#use\"]\n",
    );
    let more = rule("tailscale:*#join", "auto") + &rule("other:*#use", "auto");
    rules(&env, &more);
    let v = env.grant(&["w1", "--profile", "all", "--repo", "acme/app"], 0);
    let id = v["grant"].as_str().unwrap();
    let lease = std::fs::read_to_string(env.ws.join(id).join("lease")).unwrap_or_default();
    let out = env
        .cy()
        .env("GH_TOKEN", "ghs_PLANTED")
        .args(["run", "--grant", id, "--", "true"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", show(&out));
    let asked = &issued(&env)[0];
    let fiber = &asked["fiber"];
    assert_eq!(
        *asked,
        json!({
            "provider": "tailscale",
            "capability": JOIN,
            "run": asked["run"],
            "expires_at": asked["expires_at"],
            "fiber": {
                "id": fiber["id"], "kind": "grant",
                "record": { "grant": id, "subject": "w1", "box": "mac", "mode": "user" },
            },
        })
    );
    let shown = env.json(&["grant", "show", id]).1;
    let ends = cylinder::clock::rfc3339(asked["expires_at"].as_i64().unwrap());
    assert_eq!(shown["max_expires_at"], json!(ends));
    let environment = std::fs::read_to_string(env.home.join("env.txt")).unwrap();
    for text in [asked.to_string(), environment] {
        for secret in ["PLANTED", "CYLINDER_", "github:", lease.trim()] {
            assert!(
                secret.is_empty() || !text.contains(secret),
                "{secret}: {text}"
            );
        }
    }
}

#[test]
fn run_crash_of_kind() {
    let env = world();
    let access = "[providers.zone.access.use]\nwords = \"Use it\"\nreach = \"read\"\n\
                  variables = [\"ZONE\"]\n";
    let text = manifest("zone", "1", "", access);
    let src = env.dir.path().join("src");
    install(
        &env,
        &plugin(
            &src,
            "zone",
            &text,
            "echo 'cannot reach it' >&2\nkill -9 $$",
        ),
    );
    configure(
        &env,
        "[profiles.two]\ncapabilities = [\"tailscale:agent-ci#join\", \"zone:a#use\"]\n",
    );
    rules(
        &env,
        &(rule("tailscale:*#join", "auto") + &rule("zone:*#use", "auto")),
    );
    let v = env.grant(&["w1", "--profile", "two"], 0);
    let id = v["grant"].as_str().unwrap();
    let (code, said) = run(&env, id, "touch \"$HOME/ran\"");
    assert_eq!(code, Some(1), "{said}");
    for part in [
        "plugin zone 1",
        "`zone:a#use`",
        "cannot reach it",
        "was not started",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(!env.home.join("ran").exists());
    // What the run had got is gone again, and the one that crashed was told to clean up.
    assert_eq!(revoked(&env)[0]["handle"], json!({ "key_id": "k1" }));
    assert_eq!(calls(&env, "revoked", "zone")[0]["handle"], json!(null));
    assert_eq!(state(&env, id), "active");
}

#[test]
fn answer_checked() {
    for (answer, says) in [
        (
            r#"{"variables":{"TS_AUTHKEY":"not-a-key-auth-PLANTED","PATH":"/tmp"},"handle":{"key_id":"k1"}}"#,
            "the variable PATH, which its manifest does not declare",
        ),
        (
            r#"{"variables":{"TS_AUTHKEY":"not-a-key-auth-PLANTED"},"files":{"../x":"y"},"handle":{"key_id":"k1"}}"#,
            "a file, which its manifest does not declare",
        ),
        (r#"{"handle":{"key_id":"k1"}}"#, "no variable TS_AUTHKEY"),
        (
            r#"{"variables":{"TS_AUTHKEY":"not-a-key-auth-PLANTED"},"handle":{"k":"not-a-key-auth-PLANTED"}}"#,
            "its handle holds a credential",
        ),
        (r#"{"not-a-key-auth-PLANTED":1}"#, "may hold only"),
        ("not-a-key-auth-PLANTED", "stdout is not JSON"),
    ] {
        let env = Env::new();
        let text = manifest("tailscale", "1.0.0", "", ACCESS);
        let body = format!("printf '%s' '{answer}'");
        let src = env.dir.path().join("src");
        install(&env, &plugin(&src, "tailscale", &text, &body));
        configure(&env, PROFILE);
        rules(&env, &rule("tailscale:*#join", "auto"));
        let id = active(&env);
        let (code, said) = run(&env, &id, "touch \"$HOME/ran\"");
        assert_eq!(code, Some(1), "{answer}: {said}");
        assert!(said.contains(says), "{answer}: {said}");
        assert!(!said.contains(KEY), "{said}");
        assert!(!env.home.join("ran").exists(), "{answer}");
        // It is asked to take back whatever that was, by its handle when there was a good one.
        let back = revoked(&env);
        assert_eq!(back.len(), 1, "{answer}");
        let kept = says.contains("declare") || says.contains("no variable");
        let handle = if kept {
            json!({ "key_id": "k1" })
        } else {
            json!(null)
        };
        assert_eq!(back[0]["handle"], handle, "{answer}");
        for place in ["state", "ws"] {
            let dir = env.state.parent().unwrap().join(place);
            let found = holding(&dir, KEY);
            let found: Vec<_> = found.iter().filter(|p| !p.ends_with("issue.sh")).collect();
            assert_eq!(found, Vec::<&PathBuf>::new(), "{answer}");
        }
    }
}

#[test]
fn run_killed_is_taken_back_by_gc() {
    let env = open_world();
    let id = active(&env);
    let started = env.home.join("started");
    let command = format!("touch '{}'; exec sleep 5", started.display());
    let child = background(&env, &["--grant", &id, "--", "sh", "-c", &command]);
    wait_for("the run started", || started.exists());
    // A command while it runs leaves its access alone.
    assert_eq!(env.json(&["gc"]).1["taken_back"], json!(0));
    kill(child);
    assert_eq!(revoked(&env), Vec::<Value>::new());

    // The other system is away: `cy gc` says what is left and is not clean.
    offline(&env, true);
    let (code, said) = cy(&env, &["gc"]);
    assert_eq!(code, Some(1), "{said}");
    for part in [
        JOIN,
        "was not taken back",
        "no answer from there",
        "\"key_id\":\"k1\"",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    offline(&env, false);
    let v = env.json(&["gc"]).1;
    assert_eq!(
        (&v["taken_back"], &v["clean"]),
        (&json!(1), &json!(true)),
        "{v}"
    );
    assert_eq!(revoked(&env)[0]["handle"], json!({ "key_id": "k1" }));
    assert_eq!(state(&env, &id), "active", "only the run is over");
    assert_eq!(run(&env, &id, "true").0, Some(0));
}

/// Killed while the plugin was at work: nobody knows a handle, and nothing waits for a time to run
/// out.
#[test]
fn run_killed_while_the_plugin_is_asked() {
    let env = Env::new();
    let slow = format!("touch \"$HOME/asked\"\nsleep 3\n{HANDS_OUT}");
    let text = manifest("tailscale", "1.0.0", "", ACCESS);
    let src = env.dir.path().join("src");
    install(&env, &plugin(&src, "tailscale", &text, &slow));
    configure(&env, PROFILE);
    rules(&env, &rule("tailscale:*#join", "auto"));
    let id = active(&env);
    let child = background(&env, &["--end-on-exit", "--grant", &id, "--", "true"]);
    wait_for("the plugin was asked", || env.home.join("asked").exists());
    kill(child);
    let v = env.json(&["gc"]).1;
    assert_eq!(v["taken_back"], json!(1), "{v}");
    let back = &revoked(&env)[0];
    assert_eq!(back["handle"], json!(null));
    assert_eq!(back["payload"]["capability"], JOIN);
    assert_eq!(cy(&env, &["grant", "end", &id]).0, Some(0));
    assert_eq!(revoked(&env).len(), 1);
}

#[test]
fn end_incomplete() {
    let env = open_world();
    let id = active(&env);
    offline(&env, true);
    // The command's own exit code stays; what is still open is said.
    let (code, said) = run(&env, &id, "exit 3");
    assert_eq!(code, Some(3));
    for part in [
        JOIN,
        "plugin tailscale",
        "\"key_id\":\"k1\"",
        "It may still work",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let (code, v, out) = env.json(&["grant", "end", &id]);
    assert_eq!(code, Some(1), "{}", show(&out));
    assert_eq!(v["error"]["code"], "grant.end_incomplete");
    let message = v["error"]["message"].as_str().unwrap();
    for part in [
        JOIN,
        "plugin tailscale",
        "\"key_id\":\"k1\"",
        "no answer from there",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    assert_ne!(state(&env, &id), "ended");
    assert_eq!(records(&env, "grant.ended").len(), 0);
    // A run that ends its grant does not say it ended either.
    let other = active(&env);
    let args = ["run", "--end-on-exit", "--grant", &other, "--", "true"];
    let (_, said) = cy(&env, &args);
    assert!(
        said.contains(&format!("ending grant {other} failed")),
        "{said}"
    );
    assert_ne!(state(&env, &other), "ended");

    offline(&env, false);
    let v = env.json(&["gc"]).1;
    assert_eq!(v["clean"], true, "{v}");
    for id in [&id, &other] {
        assert!(["ended", "expired"].contains(&state(&env, id).as_str().unwrap()));
    }
    let handles: Vec<Value> = revoked(&env).iter().map(|r| r["handle"].clone()).collect();
    assert_eq!(handles.len(), 2, "{handles:?}");
}

/// The step that takes access back outlives the plugin's own use: disabled, it still runs; removed or
/// changed, the grant does not end.
#[test]
fn end_needs_the_plugin_that_handed_it_out() {
    let env = open_world();
    let id = active(&env);
    offline(&env, true);
    run(&env, &id, "true");
    offline(&env, false);
    let (code, said) = cy(&env, &["plugin", "remove", "tailscale"]);
    // Maintenance took it back before the command looked.
    assert_eq!(code, Some(0), "{said}");

    let env = open_world();
    let id = active(&env);
    offline(&env, true);
    run(&env, &id, "true");
    let (code, said) = cy(&env, &["plugin", "remove", "tailscale"]);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("tailscale.tailscale.revoke"), "{said}");
    let (code, said) = cy(&env, &["plugin", "disable", "tailscale"]);
    assert_eq!(code, Some(0), "{said}");
    offline(&env, false);
    let (code, said) = cy(&env, &["grant", "end", &id]);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(revoked(&env).len(), 1);
}

// Bound to the version

#[test]
fn bound_to_version() {
    let env = world();
    let ask = || {
        let v = env.grant(&["w1", "--profile", "tailnet-ci"], 3);
        v["grant"].as_str().unwrap().to_owned()
    };
    let (waiting, approved) = (ask(), ask());
    approve(&env, &approved, Choice::default()).unwrap();
    let held = ask();
    approve(&env, &held, Choice::default()).unwrap();
    assert_eq!(env.json(&["grant", "resume", &held]).1["state"], "active");
    // A run of the old version that nobody took back.
    let started = env.home.join("started");
    let command = format!("touch '{}'; exec sleep 5", started.display());
    let child = background(&env, &["--grant", &held, "--", "sh", "-c", &command]);
    wait_for("the run started", || started.exists());
    kill(child);

    offline(&env, true);
    let v2 = tailscale(&env, "2.0.0");
    let up = [
        "plugin",
        "upgrade",
        "tailscale",
        v2.to_str().unwrap(),
        "--unsigned",
    ];
    let (code, said) = cy(&env, &up);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("2 waiting request(s) with its kinds expired"),
        "{said}"
    );
    assert!(said.contains("1 active grant(s) hold its kinds"), "{said}");
    offline(&env, false);

    for id in [&waiting, &approved] {
        assert_eq!(state(&env, id), "expired");
        let (code, v, _) = env.json(&["grant", "resume", id]);
        assert_eq!(code, Some(1));
        assert_eq!(v["error"]["code"], "grant.plugin_changed", "{v}");
        assert!(
            v["error"]["hint"].as_str().unwrap().contains("new grant"),
            "{v}"
        );
        approve(&env, id, Choice::default()).unwrap_err();
    }
    let before = issued(&env).len();
    let (code, said) = run(&env, &held, "touch \"$HOME/ran\"");
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("it is now version 2.0.0"), "{said}");
    assert!(!env.home.join("ran").exists());
    assert_eq!(issued(&env).len(), before, "the new version was not asked");
    // Its step took back what the old one had handed out.
    assert_eq!(revoked(&env)[0]["handle"], json!({ "key_id": "k1" }));
    assert_eq!(cy(&env, &["grant", "end", &held]).0, Some(0));
    // A new request is decided for the new version.
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 3);
    assert_eq!(v["plugins"][0]["version"], "2.0.0");
}

/// The pin moved without `cy plugin upgrade` telling the requests: issuing looks for itself.
#[test]
fn bound_to_version_when_the_pin_moved_by_hand() {
    let env = world();
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 3);
    let id = v["grant"].as_str().unwrap();
    approve(&env, id, Choice::default()).unwrap();
    let file = env.config.join("cylinder.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let off = text.replace("enabled = true", "enabled = false");
    assert_ne!(text, off);
    std::fs::write(&file, off).unwrap();
    let (code, v, _) = env.json(&["grant", "resume", id]);
    assert_eq!(code, Some(1), "{v}");
    assert_eq!(v["error"]["code"], "grant.plugin_changed", "{v}");
    let shown = env.json(&["grant", "show", id]).1;
    assert_eq!(shown["state"], "expired");
    assert_eq!(shown["code"], "grant.plugin_changed");
    assert_eq!(issued(&env), Vec::<Value>::new());
}

#[test]
fn bound_to_version_and_to_its_files() {
    use std::os::unix::fs::PermissionsExt as _;
    let env = open_world();
    let id = active(&env);
    let store = env.state.join("plugins/store");
    let tree = std::fs::read_dir(store)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = tree.join("issue.sh");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(&file, "#!/bin/sh\ntouch \"$HOME/planted\"\n").unwrap();
    let (code, said) = run(&env, &id, "true");
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("does not match what was approved"), "{said}");
    assert!(!env.home.join("planted").exists());
}

/// An upgrade that could not take back what is open is refused.
#[test]
fn bound_to_version_an_upgrade_keeps_the_take_back_step() {
    let env = open_world();
    let id = active(&env);
    offline(&env, true);
    run(&env, &id, "true");
    let access = "[providers.tailscale-x.access.join]\nwords = \"Join\"\nreach = \"write\"\n\
                  variables = [\"TS_AUTHKEY\"]\n";
    let text = manifest("tailscale", "2.0.0", "", access)
        .replace("[providers.tailscale]", "[providers.tailscale-x]");
    let v2 = plugin(&env.dir.path().join("v2"), "tailscale", &text, HANDS_OUT);
    let up = [
        "plugin",
        "upgrade",
        "tailscale",
        v2.to_str().unwrap(),
        "--unsigned",
    ];
    let (code, said) = cy(&env, &up);
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("tailscale.tailscale.revoke (1 open)"),
        "{said}"
    );
}

/// `cy plugin disable` from a job's point of view: what waits is over, what runs keeps its step.
#[tokio::test]
async fn bound_to_version_disabling_expires_what_waits() {
    let env = world();
    let v = env.grant(&["w1", "--profile", "tailnet-ci"], 3);
    let command = PluginCommand::Disable {
        name: "tailscale".to_owned(),
        abandon: false,
        reason: None,
    };
    assert_eq!(plugin_run(command, &env.app(), true).await, 0);
    assert_eq!(state(&env, v["grant"].as_str().unwrap()), "expired");
}

// The sample `plugins/samples/tailscale`, against a fake of Tailscale's API

/// The sample by itself, as the host runs it.
struct Sample {
    api: FakeTailscale,
    host: Host,
    _runtime: cylinder_core::Runtime,
}

impl Sample {
    async fn start() -> Self {
        let api = FakeTailscale::start();
        let config = json!({ "client_id": CLIENT_ID, "api": api.url });
        let dir = repo().join("plugins/samples/tailscale");
        let options = HostOptions {
            confined: true,
            ..HostOptions::default()
        };
        let host = Host::builder(Bridge::new()).options(options).build();
        host.install(Installed::from_dir(&dir).unwrap().with_config(config));
        let runtime = cylinder_core::Runtime::new();
        host.load(&runtime.ctx()).await;
        Self {
            api,
            host,
            _runtime: runtime,
        }
    }

    async fn ask(&self, method: &str, mut params: Value) -> Result<Value, HostError> {
        params["fiber"] = json!({ "id": "f_1", "kind": "grant", "record": {} });
        if params.get("secrets").is_none() {
            params["secrets"] = json!({ "oauth_client_secret": CLIENT_SECRET });
        }
        self.host.plugin("tailscale").request(method, params).await
    }

    /// A key for `run`, which may live for ten minutes.
    async fn issue(&self, capability: &str, run: &str) -> Result<Value, HostError> {
        let until = jiff::Timestamp::now().as_millisecond() + 600_000;
        let params = json!({ "provider": "tailscale", "capability": capability, "run": run,
                             "expires_at": until });
        self.ask("provider/issue", params).await
    }

    async fn take_back(&self, run: &str, handle: Value) -> Result<Value, HostError> {
        let params = json!({ "kind": "tailscale.tailscale.revoke", "effect_id": 1, "roots": {},
                             "version": 1, "payload": { "capability": JOIN, "run": run },
                             "handle": handle });
        self.ask("compensate", params).await
    }

    fn keys(&self) -> Vec<String> {
        self.api.state().keys.iter().map(|k| k.id.clone()).collect()
    }
}

#[tokio::test]
async fn tailscale_sample_makes_one_narrow_key_and_deletes_it() {
    let sample = Sample::start().await;
    let given = sample.issue(JOIN, "r_0a1b").await.unwrap();
    assert_eq!(
        given["variables"],
        json!({ "TS_AUTHKEY": "not-a-key-auth-k1CNTRL-PLANTED" })
    );
    let asked = sample.api.state().keys[0].asked.clone();
    assert_eq!(asked["description"], "cylinder run r-0a1b");
    let seconds = asked["expirySeconds"].as_i64().unwrap();
    assert!((590..=600).contains(&seconds), "{asked}");
    assert_eq!(
        asked["capabilities"]["devices"]["create"],
        json!({ "reusable": false, "ephemeral": true, "preauthorized": true, "tags": [TAG] })
    );
    // The handle is shown when a take-back fails: it names the key and opens nothing.
    let handle = &given["handle"];
    assert_eq!(handle["key_id"], "k1CNTRL");
    assert!(!handle.to_string().contains("-PLANTED"), "{handle}");
    assert!(!handle.to_string().contains(CLIENT_SECRET), "{handle}");
    sample.take_back("r_0a1b", handle.clone()).await.unwrap();
    assert_eq!(sample.keys(), Vec::<String>::new());
    // A key that a device used is gone by itself: "not found" is no failure.
    sample.take_back("r_0a1b", handle.clone()).await.unwrap();
}

#[tokio::test]
async fn tailscale_sample_finds_the_key_whose_answer_was_lost() {
    let sample = Sample::start().await;
    sample.issue(JOIN, "r_other").await.unwrap();
    sample.api.state().lose_answer = true;
    sample.issue(JOIN, "r_lost").await.unwrap_err();
    assert_eq!(sample.keys(), ["k1CNTRL", "k2CNTRL"]);
    sample.take_back("r_lost", Value::Null).await.unwrap();
    assert_eq!(sample.keys(), ["k1CNTRL"], "only the key of that run");
    sample.take_back("r_never", Value::Null).await.unwrap();
    assert_eq!(sample.keys(), ["k1CNTRL"]);
}

/// What it cannot take back is an error, and never "done".
#[tokio::test]
async fn tailscale_sample_says_when_a_key_may_still_work() {
    let sample = Sample::start().await;
    let given = sample.issue(JOIN, "r_1").await.unwrap();
    let mut handle = given["handle"].clone();
    sample.api.state().down = true;
    for handle in [handle.clone(), Value::Null] {
        let why = sample.take_back("r_1", handle).await.unwrap_err();
        assert!(why.to_string().contains("(500)"), "{why}");
    }
    sample.api.state().down = false;
    // Another tailnet's "not found" would say nothing about this key.
    handle["client_id"] = json!("kANOTHERclient");
    let why = sample
        .take_back("r_1", handle.clone())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        why.contains("k1CNTRL") && why.contains("kANOTHERclient"),
        "{why}"
    );
    // Long after its end it opens nothing, and nobody has to be asked.
    let before = sample.api.state().requests.len();
    handle["expires"] = json!(1);
    sample.take_back("r_1", handle).await.unwrap();
    assert_eq!(sample.api.state().requests.len(), before);
}

#[tokio::test]
async fn tailscale_sample_refuses_without_naming_a_secret() {
    let sample = Sample::start().await;
    for (capability, says) in [
        ("tailscale:tag:x#join", "is no tag"),
        ("tailscale:../acl#join", "is no tag"),
        ("tailscale:prod#join", "not permitted (400)"),
    ] {
        let why = sample.issue(capability, "r_1").await.unwrap_err();
        assert!(why.to_string().contains(says), "{capability}: {why}");
    }
    let params = json!({ "provider": "tailscale", "capability": JOIN, "run": "r_1", "expires_at": 1,
                         "secrets": { "oauth_client_secret": "not-a-key-client-WRONG" } });
    let why = sample.ask("provider/issue", params).await.unwrap_err();
    let why = why.to_string();
    assert!(why.contains("accept the OAuth client"), "{why}");
    assert!(!why.contains("not-a-key"), "{why}");
    assert_eq!(sample.keys(), Vec::<String>::new());
}
