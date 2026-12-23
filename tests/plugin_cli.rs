//! `cy plugin …` and plugin commands through the `cy` binary: the trust model (X-7), lazy and
//! fail-closed output (X-5), and plugin compensators in `cy gc` / `cy doctor`.

mod plugin_support;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::Arc;

use assert_cmd::Command;
use cylinder_core::store::now_ms;
use cylinder_core::{Cause, DynamicKind, Journal, Roots, SharedState, Store};
use plugin_support::{copy_tree, python_fixture, repo};
use serde_json::{Value, json};

/// A fake secret; it must never appear in `cy` output.
const PLANTED: &str = "ghs_PLANTEDfakeSECRET0123456789";

const ALLOW_INSTALL: &str =
    "[[rule]]\ncapability = \"cylinder:plugins/*#install\"\nverdict = \"auto\"\n";
const ALLOW_ABANDON: &str =
    "[[rule]]\ncapability = \"cylinder:plugins/*#abandon\"\nverdict = \"auto\"\n";

struct Box {
    root: tempfile::TempDir,
}

impl Box {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        Self { root }
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn state(&self) -> PathBuf {
        self.path().join("state")
    }

    fn config(&self) -> PathBuf {
        self.path().join("config")
    }

    fn cy(&self) -> Command {
        let mut cmd = Command::cargo_bin("cy").unwrap();
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_STATE_DIR", self.state())
            .env("CYLINDER_CONFIG_DIR", self.config())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(self.path());
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        let out = self.cy().args(args).output().unwrap();
        let (o, e) = (text(&out.stdout), text(&out.stderr));
        assert!(
            !o.contains(PLANTED) && !e.contains(PLANTED),
            "planted secret printed: {o}{e}"
        );
        out
    }

    fn policy(&self, rules: &str) {
        std::fs::write(self.config().join("policy.toml"), rules).unwrap();
    }

    fn owner(&self) -> String {
        std::fs::read_to_string(self.config().join("cylinder.toml")).unwrap_or_default()
    }

    /// A copy of the Python conformance sample.
    fn sample(&self) -> PathBuf {
        let dir = self.path().join("src/conformance-py");
        if !dir.exists() {
            copy_tree(&repo().join("plugins/samples/conformance-py"), &dir);
            plugin_support::only_called_parts(&dir);
        }
        dir
    }

    fn install(&self, dir: &Path) {
        self.policy(ALLOW_INSTALL);
        let out = self.run(&["plugin", "add", dir.to_str().unwrap(), "--unsigned"]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    }

    fn journal(&self) -> Arc<Journal> {
        let store = Arc::new(Store::open(&self.state().join("cylinder.db")).unwrap());
        let roots = Roots::new().with("workspaces", self.state().join("workspaces"));
        Arc::new(Journal::new(store, roots))
    }

    fn stored(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.state().join("plugins/store"))
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Journals a committed `conformance-py.cleanup` effect carrying the planted secret.
fn plant(b: &Box, expires_at: Option<i64>) -> String {
    let journal = b.journal();
    let cause = Cause::new("test");
    let fiber = journal
        .open_fiber(&cause, "grant", &json!({ "name": "g" }), expires_at)
        .unwrap();
    let kind = DynamicKind {
        kind: "conformance-py.cleanup".to_owned(),
        version: 1,
        validate: Arc::new(|_| Ok(())),
    };
    let intent = journal
        .intent_dynamic(&cause, &fiber, &kind, "cleanup", &json!({ "item": "z" }))
        .unwrap();
    journal
        .commit_dynamic(&cause, intent, &kind.kind, &json!({ "token": PLANTED }))
        .unwrap();
    fiber
}

#[test]
fn install_is_pending_without_an_owner_factor() {
    let b = Box::new();
    let out = b.run(&["plugin", "add", b.sample().to_str().unwrap(), "--unsigned"]);
    assert_eq!(out.status.code(), Some(3));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("provides: greeter-py"), "{stdout}");
    assert!(stdout.contains("provides: greeter-py"), "{stdout}");
    assert!(stdout.contains("intents: reads and writes"), "{stdout}");
    assert!(text(&out.stderr).contains("needs the owner's `strong` approval"));
    assert!(!b.owner().contains("hash"));
    assert_eq!(b.stored(), Vec::<PathBuf>::new());

    let out = b.run(&[
        "plugin",
        "add",
        b.sample().to_str().unwrap(),
        "--unsigned",
        "--json",
    ]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "approval-pending");
    assert_eq!(v["manifest"]["name"], "conformance-py");
}

#[test]
fn install_with_the_tier_lowered_pins_and_audits() {
    let b = Box::new();
    let kept = "# the owner's own notes stay\n[kernel]\naccounts = {} # and this\n";
    std::fs::write(b.config().join("cylinder.toml"), kept).unwrap();
    b.install(&b.sample());
    let owner = b.owner();
    assert!(owner.starts_with(kept), "{owner}");
    assert!(owner.contains("[plugins.conformance-py]"), "{owner}");
    assert!(owner.contains("hash = \"sha256:"), "{owner}");
    assert!(owner.contains("version = \"1.0.0\""), "{owner}");
    let records = cylinder_core::audit::records(b.journal().store()).unwrap();
    assert!(
        records
            .iter()
            .any(|r| r.action == "plugin.install" && r.subject == "conformance-py"),
        "{records:?}"
    );
    let list = text(&b.run(&["plugin", "list"]).stdout);
    assert!(
        list.contains("conformance-py 1.0.0 enabled unsigned"),
        "{list}"
    );
    // The stored copy is read-only.
    let stored = &b.stored()[0];
    let meta = std::fs::metadata(stored.join("plugin.py")).unwrap();
    assert!(meta.permissions().readonly());
}

#[test]
fn an_unsigned_plugin_needs_the_flag() {
    let b = Box::new();
    b.policy(ALLOW_INSTALL);
    let out = b.run(&["plugin", "add", b.sample().to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("is not signed"), "{stderr}");
    assert!(stderr.contains("--unsigned"), "{stderr}");
}

fn keygen(dir: &Path, name: &str) -> (PathBuf, String) {
    let key = dir.join(name);
    let status = std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"])
        .arg(&key)
        .status()
        .unwrap();
    assert!(status.success());
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    (key, public.trim().to_owned())
}

fn sign(b: &Box, plugin: &Path, key: &Path) {
    let hash = text(&b.run(&["plugin", "hash", plugin.to_str().unwrap()]).stdout);
    let mut child = std::process::Command::new("ssh-keygen")
        .args(["-Y", "sign", "-n", "cylinder-plugin", "-f"])
        .arg(key)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{}\n", hash.trim()).as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    std::fs::write(plugin.join("cylinder-plugin.sig"), out.stdout).unwrap();
}

#[test]
fn signed_plugins_verify_against_trusted_publishers() {
    let b = Box::new();
    let keys = b.path().join("keys");
    std::fs::create_dir_all(&keys).unwrap();
    let (key, public) = keygen(&keys, "acme");
    let (_, stranger) = keygen(&keys, "stranger");
    let plugin = b.sample();
    sign(&b, &plugin, &key);
    b.policy(ALLOW_INSTALL);

    std::fs::write(
        b.config().join("cylinder.toml"),
        format!("[trust.publishers]\nacme = {stranger:?}\n"),
    )
    .unwrap();
    let out = b.run(&["plugin", "add", plugin.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("no trusted publisher's key verifies it"),
        "{}",
        text(&out.stderr)
    );

    std::fs::write(
        b.config().join("cylinder.toml"),
        format!("[trust.publishers]\nacme = {public:?}\n"),
    )
    .unwrap();
    let out = b.run(&["plugin", "add", plugin.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("signed by acme"));
    assert!(b.owner().contains("publisher = \"acme\""), "{}", b.owner());
    assert!(b.owner().contains("signed = true"));
}

#[test]
fn plugin_commands_run_and_a_tampered_plugin_never_does() {
    let b = Box::new();
    b.install(&b.sample());
    let out = b.run(&["hello-py", "a", "b"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "hello from conformance-py: a b");
    assert_eq!(b.run(&["hello-py", "fail"]).status.code(), Some(5));
    // Running it twice left the stored tree as pinned (no bytecode cache was written into it).
    assert_eq!(b.run(&["plugin", "doctor"]).status.code(), Some(0));

    let stored = b.stored()[0].clone();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stored, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(
            stored.join("plugin.py"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
    }
    let code = std::fs::read_to_string(stored.join("plugin.py")).unwrap();
    std::fs::write(stored.join("plugin.py"), code + "\nraise SystemExit(99)\n").unwrap();
    let out = b.run(&["hello-py", "a"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout), "");
    assert!(
        text(&out.stderr).contains("does not match its pin"),
        "{}",
        text(&out.stderr)
    );
    let doctor = b.run(&["plugin", "doctor"]);
    assert_eq!(doctor.status.code(), Some(1));
    assert!(
        text(&doctor.stdout).contains("it will not run"),
        "{}",
        text(&doctor.stdout)
    );

    // A changed manifest keeps the plugin from loading at all.
    std::fs::set_permissions(
        stored.join("cylinder-plugin.toml"),
        std::os::unix::fs::PermissionsExt::from_mode(0o644),
    )
    .unwrap();
    let manifest = std::fs::read_to_string(stored.join("cylinder-plugin.toml")).unwrap();
    std::fs::write(stored.join("cylinder-plugin.toml"), manifest + "\n").unwrap();
    let out = b.run(&["hello-py", "a"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("stored manifest does not match its pin"),
        "{}",
        text(&out.stderr)
    );
}

const PASS: &str =
    "@plugin.on('render/output', 'waterfall')\ndef d(ctx, args, next):\n    return next(args)\n";

#[test]
fn upgrade_shows_the_manifest_diff() {
    let b = Box::new();
    let src = b.path().join("src");
    let v1 = python_fixture(&src.join("v1"), "greeter-up", "intents = [\"greets\"]", "");
    b.install(&v1);
    let before = b.owner();
    let v2 = python_fixture(
        &src.join("v2"),
        "greeter-up",
        "intents = [\"greets\"]\n[[listen]]\nevent = \"render/output\"\nmode = \"waterfall\"",
        PASS,
    );
    let manifest = std::fs::read_to_string(v2.join("cylinder-plugin.toml")).unwrap();
    std::fs::write(
        v2.join("cylinder-plugin.toml"),
        manifest.replace("version = \"1.0.0\"", "version = \"1.1.0\""),
    )
    .unwrap();

    b.policy("");
    let out = b.run(&[
        "plugin",
        "upgrade",
        "greeter-up",
        v2.to_str().unwrap(),
        "--unsigned",
    ]);
    assert_eq!(out.status.code(), Some(3));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("changed version: 1.0.0 -> 1.1.0"),
        "{stdout}"
    );
    assert!(
        stdout.contains("added listen: render/output (waterfall)"),
        "{stdout}"
    );
    assert_eq!(b.owner(), before);

    b.policy(ALLOW_INSTALL);
    let out = b.run(&[
        "plugin",
        "upgrade",
        "greeter-up",
        v2.to_str().unwrap(),
        "--unsigned",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_ne!(b.owner(), before);
    assert!(b.owner().contains("version = \"1.1.0\""));
}

#[test]
fn disable_is_the_kill_switch() {
    let b = Box::new();
    b.install(&b.sample());
    assert_eq!(
        b.run(&["plugin", "disable", "conformance-py"])
            .status
            .code(),
        Some(0)
    );
    let out = b.run(&["hello-py"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("unknown command `hello-py`"));
    assert!(text(&b.run(&["plugin", "list"]).stdout).contains("disabled"));
    assert_eq!(
        b.run(&["plugin", "enable", "conformance-py"]).status.code(),
        Some(0)
    );
    assert_eq!(b.run(&["hello-py"]).status.code(), Some(0));
    let actions: Vec<String> = cylinder_core::audit::records(b.journal().store())
        .unwrap()
        .into_iter()
        .filter(|r| r.subject == "conformance-py")
        .map(|r| r.action)
        .collect();
    assert_eq!(
        actions,
        ["plugin.install", "plugin.disable", "plugin.enable"]
    );
}

#[test]
fn removing_a_plugin_with_open_effects_is_refused() {
    let b = Box::new();
    b.install(&b.sample());
    plant(&b, None);
    let out = b.run(&["plugin", "remove", "conformance-py"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("still has 1 open durable effect(s) (conformance-py.cleanup)"),
        "{stderr}"
    );
    assert!(stderr.contains("--abandon"), "{stderr}");
    // Disabling is always possible: what undoes the effects stays.
    let out = b.run(&["plugin", "disable", "conformance-py"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("still has open effects"));
    assert!(b.owner().contains("[plugins.conformance-py]"));
    let out = b.run(&["plugin", "remove", "conformance-py", "--abandon"]);
    assert_eq!(out.status.code(), Some(3), "abandon is strong by default");
    b.policy(&format!("{ALLOW_INSTALL}{ALLOW_ABANDON}"));
    let out = b.run(&["plugin", "remove", "conformance-py", "--abandon"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(!b.owner().contains("conformance-py"));
    assert_eq!(b.stored(), Vec::<PathBuf>::new());
}

#[test]
fn project_requests_are_reported_and_never_installed() {
    let b = Box::new();
    let project = b.path().join("project");
    std::fs::create_dir_all(project.join(".cylinder")).unwrap();
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(
        project.join(".cylinder/cylinder.toml"),
        "requires = [\"hetzner\"]\n",
    )
    .unwrap();
    let out = b
        .cy()
        .args(["plugin", "doctor"])
        .current_dir(project.join("src"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        text(&out.stdout).contains("wants plugin hetzner"),
        "{}",
        text(&out.stdout)
    );
    assert_eq!(b.owner(), "");
    assert_eq!(b.stored(), Vec::<PathBuf>::new());
}

#[test]
fn schema_is_printed() {
    let b = Box::new();
    let out = b.run(&["plugin", "schema"]);
    assert_eq!(out.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["definitions"]["Manifest"].is_object());
    assert!(v["methods"]["next/invoke"].is_object());
}

fn redactor(src: &Path, name: &str, body: &str) -> PathBuf {
    python_fixture(
        src,
        name,
        "[[listen]]\nevent = \"render/output\"\nmode = \"waterfall\"",
        body,
    )
}

#[test]
fn output_passes_through_redaction() {
    let b = Box::new();
    b.install(&b.sample());
    let dir = redactor(
        &b.path().join("src"),
        "scrub",
        &format!(
            "@plugin.on('render/output', 'waterfall')\ndef r(ctx, args, next):\n    \
             args['text'] = args['text'].replace({PLANTED:?}, '[redacted]')\n    return next(args)\n"
        ),
    );
    b.install(&dir);
    let out = b.run(&["hello-py", PLANTED]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "hello from conformance-py: [redacted]");
}

#[test]
fn a_crashing_redaction_plugin_fails_output_closed() {
    let b = Box::new();
    b.install(&b.sample());
    let dir = redactor(
        &b.path().join("src"),
        "broken-scrub",
        "@plugin.on('render/output', 'waterfall')\ndef r(ctx, args, next):\n    os._exit(2)\n",
    );
    b.install(&dir);
    let out = b.run(&["hello-py", "visible"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout), "");
    let stderr = text(&out.stderr);
    assert!(stderr.contains("output withheld"), "{stderr}");
    assert!(!stderr.contains("visible"), "{stderr}");
}

#[test]
fn gc_and_doctor_use_plugin_compensators() {
    let b = Box::new();
    b.install(&b.sample());
    plant(&b, Some(now_ms() - 1000));
    let doctor = text(&b.run(&["doctor"]).stdout);
    assert!(!doctor.contains("missing compensator"), "{doctor}");
    // `cy doctor`, like every non-hot command, already ran the lifecycle backstop that expired
    // the planted effect through the plugin's compensator; `cy gc` finds it clean.
    let out = b.run(&["gc", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["clean"], true, "{v}");
    let state = SharedState::open(b.journal().store().clone()).unwrap();
    let cleaned = state.as_plugin("test").get("shared/cleaned/py/z").unwrap();
    assert_eq!(cleaned.map(|e| e.value), Some(json!(true)));
    b.run(&["plugin", "list", "--json"]);
    b.run(&["doctor", "--json"]);
}

/// The tables of a kind `NAME`, whose access is the grant itself.
const KIND: &str = "[providers.NAME]\nper = \"grant\"\n[providers.NAME.access.use]\n\
                    words = \"Use {resource}\"\nreach = \"write\"\n";

/// Everything a plugin can do in a grant is shown before the owner says yes, also when he does not.
#[test]
fn shows_guard_and_kinds() {
    let b = Box::new();
    let kind = "[guard]\ndescription = \"No joins at night\"\n\
                [providers.tailnet]\nsecrets = [\"client_secret\"]\n\
                [providers.tailnet.access.join]\n\
                words = \"Join your tailnet with the tag {resource}\"\nreach = \"write\"\n\
                lowest = \"word\"\nvariables = [\"TS_AUTHKEY\"]\n";
    let dir = python_fixture(&b.path().join("src"), "tailnet", kind, "");
    let add = ["plugin", "add", dir.to_str().unwrap(), "--unsigned"];
    let out = b.run(&add);
    assert_eq!(out.status.code(), Some(3), "strong by default");
    let shown = text(&out.stdout) + &text(&out.stderr);
    for part in [
        "guard: asked about every new request",
        "the request is refused: No joins at night",
        "kind tailnet: hands out access for each run and takes it back; needs your secret \
         client_secret",
        "kind tailnet#join: \"Join your tailnet with the tag {resource}\"; write access; at least \
         word; a run receives TS_AUTHKEY",
    ] {
        assert!(shown.contains(part), "{part}\n{shown}");
    }
    assert_eq!(b.owner(), "");

    // The rules it suggests are text for the owner; none of them is written.
    b.policy(ALLOW_INSTALL);
    let out = b.run(&add);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("[[rule]]\ncapability = \"tailnet:*#join\"\nverdict = \"word\""),
        "{}",
        text(&out.stdout)
    );
    let policy = std::fs::read_to_string(b.config().join("policy.toml")).unwrap();
    assert_eq!(policy, ALLOW_INSTALL);
}

#[test]
fn upgrade_shows_added_access() {
    let b = Box::new();
    let src = b.path().join("src");
    let kind = KIND.replace("NAME", "web");
    b.install(&python_fixture(&src.join("v1"), "web", &kind, ""));
    let more = format!(
        "{kind}[providers.web.access.wipe]\nwords = \"Delete everything on {{resource}}\"\n\
         reach = \"admin\"\n"
    );
    let v2 = python_fixture(&src.join("v2"), "web", &more, "");
    let up = [
        "plugin",
        "upgrade",
        "web",
        v2.to_str().unwrap(),
        "--unsigned",
    ];
    let before = b.owner();
    b.policy("");
    let out = b.run(&up);
    assert_eq!(out.status.code(), Some(3));
    let shown = text(&out.stdout) + &text(&out.stderr);
    assert!(
        shown.contains(
            "added kinds: kind web#wipe: \"Delete everything on {resource}\"; admin access"
        ),
        "{shown}"
    );
    assert_eq!(
        b.owner(),
        before,
        "the pin moves only when the owner says so"
    );
    b.policy(ALLOW_INSTALL);
    assert_eq!(b.run(&up).status.code(), Some(0));
    assert_ne!(b.owner(), before);
}

/// `web` and `web-app` may both be called what they are, but one kind belongs to one plugin.
#[test]
fn a_kind_of_another_plugin_is_refused() {
    let b = Box::new();
    let src = b.path().join("src");
    b.install(&python_fixture(
        &src,
        "web",
        &KIND.replace("NAME", "web-app"),
        "",
    ));
    let before = b.owner();
    let second = python_fixture(&src, "web-app", &KIND.replace("NAME", "web-app"), "");
    let out = b.run(&["plugin", "add", second.to_str().unwrap(), "--unsigned"]);
    assert_eq!(out.status.code(), Some(1));
    let said = text(&out.stderr);
    assert!(
        said.contains("the kind `web-app` belongs to the installed plugin `web`"),
        "{said}"
    );
    assert_eq!(b.owner(), before);
}

/// A plugin that listens for requests, or whose access is used only inside its own command, is never
/// called for either in this version, so it is not installed, not upgraded to and not switched on.
#[test]
fn a_plugin_nothing_would_call_is_refused() {
    let b = Box::new();
    b.policy(ALLOW_INSTALL);
    let src = b.path().join("src");
    let listens = |event: &str| format!("[[listen]]\nevent = \"{event}\"\nmode = \"waterfall\"");
    for (name, manifest, what) in [
        (
            "p1",
            listens("policy/decide"),
            "listener on `policy/decide`",
        ),
        ("p2", listens("lease/minted"), "listener on `lease/minted`"),
        (
            "p3",
            KIND.replace("NAME", "p3").replace("grant", "command"),
            "kind `p3` with `per = \"command\"`",
        ),
    ] {
        let dir = python_fixture(&src, name, &manifest, "");
        let out = b.run(&["plugin", "add", dir.to_str().unwrap(), "--unsigned"]);
        assert_eq!(out.status.code(), Some(1), "{name}");
        let err = text(&out.stderr);
        assert!(err.contains(what), "{err}");
        assert!(err.contains("declares a `[guard]`"), "{err}");
    }
    assert!(!b.owner().contains("p1"));
    assert_eq!(b.stored(), Vec::<PathBuf>::new());

    let v1 = python_fixture(&src.join("v1"), "guard", "", "");
    b.install(&v1);
    let v2 = python_fixture(&src.join("v2"), "guard", &listens("grant/approve"), "");
    let before = b.owner();
    let up = [
        "plugin",
        "upgrade",
        "guard",
        v2.to_str().unwrap(),
        "--unsigned",
    ];
    assert_eq!(b.run(&up).status.code(), Some(1));
    assert_eq!(b.owner(), before);
}

/// A built-in name, one that looks like it, a kind under another name and a service of the host are
/// refused by every command that would put the plugin to use, and nothing changes.
#[test]
fn reserved_names() {
    use cylinder::plugins::trust::{OwnerConfig, candidate, copy_into_store};

    let b = Box::new();
    b.policy(ALLOW_INSTALL);
    let src = b.path().join("src");
    for (name, manifest, says) in [
        ("github", "", "`github` is the name of a built-in part"),
        ("k8s", "", "`k8s` is the name of a built-in part"),
        ("githab", "", "`githab` looks like the built-in `github`"),
        (
            "mirror",
            &KIND.replace("NAME", "github"),
            "the kind `github` is the name of a built-in part",
        ),
        (
            "helper",
            "provides = [\"project-source\"]",
            "the service `project-source` is cylinder's own",
        ),
    ] {
        let dir = python_fixture(&src, name, manifest, "");
        let out = b.run(&[
            "plugin",
            "add",
            dir.to_str().unwrap(),
            "--unsigned",
            "--json",
        ]);
        assert_eq!(out.status.code(), Some(1), "{name}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["error"]["code"], "plugin-reserved-name", "{v}");
        assert!(
            v["error"]["message"].as_str().unwrap().contains(says),
            "{v}"
        );
    }
    assert_eq!(b.owner(), "");
    assert_eq!(b.stored(), Vec::<PathBuf>::new());

    let good = python_fixture(&src.join("v1"), "helper", "", "");
    b.install(&good);
    let before = b.owner();
    let bad = src.join("helper");
    let out = b.run(&[
        "plugin",
        "upgrade",
        "helper",
        bad.to_str().unwrap(),
        "--unsigned",
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("project-source"));
    assert_eq!(b.owner(), before);

    // A pin written by hand, or by a `cy` that did not check names yet.
    let dir = src.join("githab");
    let found = candidate(&dir, &std::collections::BTreeMap::new(), true).unwrap();
    let mut config = OwnerConfig::load(&b.config()).unwrap();
    let mut pin = config.pin("helper").unwrap();
    "githab".clone_into(&mut pin.name);
    pin.source = dir.display().to_string();
    pin.hash = found.hash;
    pin.manifest =
        cylinder_plugin_host::tree::file_hash(&dir.join("cylinder-plugin.toml")).unwrap();
    pin.enabled = false;
    config.set_pin(&pin);
    config.save().unwrap();
    copy_into_store(&b.state(), &dir).unwrap();
    let before = b.owner();
    for args in [&["plugin", "enable", "githab"][..], &["plugin", "sync"]] {
        let out = b.run(args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let said = text(&out.stdout) + &text(&out.stderr);
        assert!(said.contains("looks like the built-in `github`"), "{said}");
    }
    assert_eq!(b.owner(), before);
}

/// TOML has two ways to write a table, and both can be changed.
#[test]
fn a_plugin_entry_may_be_an_inline_table() {
    use cylinder::plugins::trust::OwnerConfig;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cylinder.toml");
    let entry = "{ hash = \"sha256:00\", manifest = \"sha256:00\", version = \"1\", source = \"x\", \
                 enabled = true }";
    for text in [
        format!("[plugins]\ngreeter = {entry}\n"),
        format!("plugins = {{ greeter = {entry} }}\n"),
    ] {
        std::fs::write(&file, text).unwrap();
        let mut config = OwnerConfig::load(dir.path()).unwrap();
        assert!(config.pin("greeter").unwrap().enabled);
        config.disable("greeter", false);
        let mut pin = config.pin("greeter").unwrap();
        assert!(!pin.enabled);
        "other".clone_into(&mut pin.name);
        config.set_pin(&pin);
        config.remove("greeter");
        assert_eq!(config.pins().into_keys().collect::<Vec<_>>(), ["other"]);
    }
    for text in ["plugins = 5\n", "[plugins]\ngreeter = 5\n"] {
        std::fs::write(&file, text).unwrap();
        assert!(OwnerConfig::load(dir.path()).is_err(), "{text}");
    }
}
