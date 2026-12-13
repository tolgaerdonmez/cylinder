//! codehash-exec: secrets bound to one program by cdhash, delivered only by `cy exec` over a
//! pipe, with the box identity in a Keychain item only `cy` can read.
//!
//! macOS only. Every test uses its own throwaway keychain file (`security create-keychain` with
//! a test password, deleted afterwards) - never the login keychain - and runs `cy` with
//! `CYLINDER_NO_TTY=1` and no terminal, so no Keychain dialog can appear. Set
//! `CYLINDER_SKIP_MACOS_SECURITY_TESTS` to skip them where `security` and `codesign` cannot work
//! (the nix build user has no keychain).
//!
//! `cy` as cargo links it is not hardened, so these tests run it with
//! `CYLINDER_TEST_ALLOW_UNHARDENED=1` (honored by debug builds only); the refusal without it is
//! tested here too.

#![cfg(target_os = "macos")]

mod secret_fixture;

use std::path::{Path, PathBuf};
use std::process::Command;

use secret_fixture::Env;
use serde_json::Value;

const USERNAME: &str = "PLANTEDboundUSERNAME0123";
const PASSWORD: &str = "PLANTEDboundPASSWORD0123456789";
const OTHER: &str = "PLANTEDunboundOTHER0123456789";
/// Lifts the refusal of an unhardened `cy` (debug builds only); every `cy` here gets it.
const ALLOW_UNHARDENED: &str = "CYLINDER_TEST_ALLOW_UNHARDENED";
/// An `extra` entry that takes the override away again.
const STRICT: (&str, &str) = (ALLOW_UNHARDENED, "");

fn skip() -> bool {
    if std::env::var_os("CYLINDER_SKIP_MACOS_SECURITY_TESTS").is_some() {
        eprintln!("skipped: CYLINDER_SKIP_MACOS_SECURITY_TESTS is set");
        return true;
    }
    false
}

fn run(program: &str, args: &[&str]) -> (bool, String) {
    let out = Command::new(program).args(args).output().unwrap();
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

fn search_list() -> Vec<String> {
    run("/usr/bin/security", &["list-keychains", "-d", "user"])
        .1
        .lines()
        .map(|l| l.trim().trim_matches('"').to_owned())
        .filter(|l| !l.is_empty())
        .collect()
}

/// A throwaway keychain file, unlocked with a test password, deleted on drop (and taken off the
/// user's search list if `security` put it there).
struct Keychain {
    path: PathBuf,
}

impl Keychain {
    fn new(dir: &Path) -> Self {
        let path = dir.join("cylinder-test.keychain-db");
        let p = path.to_str().unwrap();
        let (ok, out) = run(
            "/usr/bin/security",
            &["create-keychain", "-p", "test-only", p],
        );
        assert!(ok, "{out}");
        let (ok, out) = run("/usr/bin/security", &["set-keychain-settings", p]);
        assert!(ok, "{out}");
        let (ok, out) = run(
            "/usr/bin/security",
            &["unlock-keychain", "-p", "test-only", p],
        );
        assert!(ok, "{out}");
        Self { path }
    }

    /// The ACL dump (attributes and access lists only, never the data).
    fn acl(&self) -> String {
        run(
            "/usr/bin/security",
            &["dump-keychain", "-a", self.path.to_str().unwrap()],
        )
        .1
    }
}

impl Drop for Keychain {
    fn drop(&mut self) {
        let p = self.path.to_str().unwrap().to_owned();
        let _ = run("/usr/bin/security", &["delete-keychain", &p]);
        let list = search_list();
        if list.contains(&p) {
            let keep: Vec<&str> = list
                .iter()
                .map(String::as_str)
                .filter(|k| *k != p)
                .collect();
            let mut args = vec!["list-keychains", "-d", "user", "-s"];
            args.extend(keep);
            let _ = run("/usr/bin/security", &args);
        }
    }
}

fn cdhash(path: &Path) -> String {
    let (_, out) = run("/usr/bin/codesign", &["-dvvv", path.to_str().unwrap()]);
    out.lines()
        .find_map(|l| l.strip_prefix("CDHash="))
        .unwrap_or_else(|| panic!("no CDHash for {}: {out}", path.display()))
        .to_owned()
}

/// A copy of `src` at `dst`, ad-hoc signed with the hardened runtime (and `identifier`, which
/// changes the cdhash).
fn hardened(src: &Path, dst: &Path, identifier: &str) {
    std::fs::copy(src, dst).unwrap();
    let (ok, out) = run(
        "/usr/bin/codesign",
        &[
            "-f",
            "-s",
            "-",
            "-o",
            "runtime",
            "-i",
            identifier,
            dst.to_str().unwrap(),
        ],
    );
    assert!(ok, "{out}");
}

fn probe() -> PathBuf {
    let cy = PathBuf::from(env!("CARGO_BIN_EXE_cy"));
    let probe = cy.parent().unwrap().join("examples").join("exec_probe");
    assert!(
        probe.is_file(),
        "build the example first: {}",
        probe.display()
    );
    probe
}

struct Box {
    env: Env,
    keychain: Keychain,
    bin: tempfile::TempDir,
    ws: tempfile::TempDir,
    results: tempfile::TempDir,
    /// How many sops calls the setup made (before the migration).
    sops_before: usize,
}

impl Box {
    /// A project with the `agent` file (username, password, other) published for this box,
    /// the box migrated to a throwaway keychain, and a hardened probe at `bin/helper`.
    fn new() -> Self {
        let env = Env::new();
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
        env.set("agent", "username", USERNAME);
        env.set("agent", "password", PASSWORD);
        env.set("agent", "other", OTHER);
        env.publish("agent secrets");
        env.configure_top(
            "box = \"mac\"\n",
            "\n[identity]\nname = \"Ada\"\nemail = \"ada@example.com\"\n\
             [profiles.bound]\ncapabilities = [\"secret:acme/app/agent/password#read\"]\n\
             [profiles.unbound]\ncapabilities = [\"secret:acme/app/agent/other#read\"]\n",
        );
        let keychain = Keychain::new(env.root());
        let bin = tempfile::tempdir().unwrap();
        hardened(&probe(), &bin.path().join("helper"), "exec-probe");
        let b = Self {
            env,
            keychain,
            bin,
            ws: tempfile::tempdir().unwrap(),
            results: tempfile::tempdir().unwrap(),
            sops_before: 0,
        };
        let keychain = b.keychain.path.to_str().unwrap().to_owned();
        let (code, out, err) = b.cy(
            None,
            &["keychain", "migrate", "--keychain", &keychain, "--json"],
        );
        assert_eq!(code, 0, "{out}\n{err}");
        let sops_before = b.env.sops_envs().len();
        Self { sops_before, ..b }
    }

    fn helper(&self) -> PathBuf {
        self.bin.path().join("helper")
    }

    /// `cy args` (or another `cy` binary) with a clean environment plus `extra`; asserts no
    /// planted value is printed, except on stdout by the probe itself (`allow_probe`).
    fn cy_with(
        &self,
        cy: Option<&Path>,
        extra: &[(&str, &str)],
        args: &[&str],
        allow_probe: bool,
    ) -> (i32, String, String) {
        let program = cy.map_or_else(
            || PathBuf::from(env!("CARGO_BIN_EXE_cy")),
            Path::to_path_buf,
        );
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_STATE_DIR", self.env.project.state())
            .env("CYLINDER_CONFIG_DIR", self.env.config_dir())
            .env("HOME", self.env.root())
            .env("CYLINDER_NO_TTY", "1")
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("CYLINDER_WORKSPACE_DIR", self.ws.path())
            .env("RESULTS", self.results.path())
            .env(ALLOW_UNHARDENED, "1")
            .current_dir(self.env.work())
            .stdin(std::process::Stdio::null());
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let out = cmd.args(args).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        for value in [USERNAME, PASSWORD, OTHER] {
            assert!(
                !stderr.contains(value),
                "cy {args:?} printed a secret:\n{stderr}"
            );
            assert!(
                allow_probe || !stdout.contains(value),
                "cy {args:?} printed a secret:\n{stdout}"
            );
        }
        (out.status.code().unwrap_or(-1), stdout, stderr)
    }

    fn cy(&self, cy: Option<&Path>, args: &[&str]) -> (i32, String, String) {
        self.cy_with(cy, &[], args, false)
    }

    fn bind(&self, program: &Path) -> Value {
        self.env.owner(
            &[
                "bind",
                "add",
                "login",
                "--program",
                program.to_str().unwrap(),
                "--secret",
                "agent/username",
                "--secret",
                "agent/password",
                "--arg",
                "--mode",
                "--arg",
                "two words",
            ],
            None,
        )
    }

    fn exec(&self, extra: &[(&str, &str)]) -> (i32, String, String) {
        self.cy_with(None, extra, &["exec", "acme/app", "login"], true)
    }

    fn audit(&self) -> Vec<(String, String, Value)> {
        let journal = cylinder::state::open(&self.env.project.state()).unwrap();
        cylinder_core::audit::records(journal.store())
            .unwrap()
            .into_iter()
            .map(|r| (r.action, r.subject, serde_json::from_str(&r.data).unwrap()))
            .collect()
    }

    fn grant(&self, profile: &str) -> String {
        let (code, out, err) = self.cy(None, &["grant", "job", "--profile", profile, "--json"]);
        assert_eq!(code, 0, "{out}\n{err}");
        let v: Value = serde_json::from_str(&out).unwrap();
        v["grant"].as_str().unwrap().to_owned()
    }
}

/// The grant path refuses bound keys, and still serves the others from the Keychain root.
fn grant_path(b: &Box) {
    let g = b.grant("bound");
    let (code, out, err) = b.cy(None, &["run", "--grant", &g, "--", "true"]);
    assert_ne!(code, 0, "{out}");
    assert!(err.contains("is bound to the program of binding"), "{err}");
    let g = b.grant("unbound");
    let job = "cat \"$CYLINDER_SECRETS_DIR/acme/app/agent/other\" > \"$RESULTS/other\"";
    let (code, out, err) = b.cy(None, &["run", "--grant", &g, "--", "sh", "-c", job]);
    assert_eq!(code, 0, "{out}\n{err}");
    assert_eq!(
        std::fs::read_to_string(b.results.path().join("other")).unwrap(),
        OTHER
    );
}

#[test]
fn the_approved_program_gets_its_secrets_only_over_the_pipe() {
    if skip() {
        return;
    }
    let b = Box::new();
    let state = b.env.project.state();
    assert!(
        !state.join("root/age.key").exists(),
        "the plain identity is removed"
    );
    let cy_hash = cdhash(Path::new(env!("CARGO_BIN_EXE_cy")));
    let acl = b.keychain.acl();
    assert!(acl.contains(&format!("cdhash H\"{cy_hash}\"")), "{acl}");
    assert_eq!(
        acl.matches("cdhash H\"").count(),
        1,
        "only cy is trusted: {acl}"
    );
    let (code, out, _) = b.cy(None, &["keychain", "status", "--json"]);
    assert_eq!(code, 0, "{out}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["root"], "keychain");
    assert_eq!(status["recipient"], b.env.mac.as_str());

    let report = b.bind(&b.helper());
    assert!(
        report["signed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "agent")
    );
    let manifest = b.env.text(".cylinder/secrets.manifest");
    let helper_hash = cdhash(&b.helper());
    assert!(manifest.contains("version = 3"), "{manifest}");
    assert!(manifest.contains(&helper_hash), "{manifest}");
    b.env.publish("bind login");

    // A variable in cy's environment never reaches the program.
    let (code, out, err) = b.exec(&[("LEAK", PASSWORD)]);
    assert_eq!(code, 0, "{out}\n{err}");
    let got: Value = serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(got["read"], true);
    assert_eq!(got["secrets"]["agent/username"], USERNAME);
    assert_eq!(got["secrets"]["agent/password"], PASSWORD);
    assert!(
        got["secrets"].get("agent/other").is_none(),
        "only bound keys"
    );
    let env = got["env"].as_object().unwrap();
    let names: Vec<&str> = env.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        ["CYLINDER_SECRETS_FD", "HOME", "PATH"],
        "a clean environment"
    );
    for v in env.values() {
        let v = v.as_str().unwrap();
        assert!(
            !v.contains(PASSWORD) && !v.contains(USERNAME),
            "env carries a secret"
        );
    }
    let argv: Vec<&str> = got["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    let real = std::fs::canonicalize(b.helper()).unwrap();
    assert_eq!(argv, [real.to_str().unwrap(), "--mode", "two words"]);
    assert_eq!(
        got["open_fds"],
        serde_json::json!([]),
        "nothing else is inherited"
    );

    let audit = b.audit();
    let delivered = audit
        .iter()
        .find(|(a, _, _)| a == "exec.bound.delivered")
        .expect("audited");
    assert_eq!(delivered.1, "acme/app/login");
    assert_eq!(delivered.2["cdhash"], helper_hash.as_str());
    assert!(!format!("{audit:?}").contains(PASSWORD));

    grant_path(&b);

    // Since the migration sops never ran: every read decrypted inside cy, so the box identity
    // never reached a sops environment.
    assert_eq!(
        b.env.sops_envs().len(),
        b.sops_before,
        "{:?}",
        b.env.sops_envs()
    );
    let (_, out, _) = b.cy(None, &["doctor", "--offline", "--json"]);
    let doctor: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert!(
        doctor["separation"]
            .as_str()
            .unwrap()
            .starts_with("keychain-bound (secrets only"),
        "{doctor}"
    );
}

/// `cy exec` refuses a default branch it could not fetch, and a manifest older than the serial
/// it accepted, which it keeps in the Keychain root (not in a file another program could edit).
#[test]
fn exec_refuses_a_stale_or_rolled_back_manifest() {
    if skip() {
        return;
    }
    let b = Box::new();
    b.bind(&b.helper());
    b.env.publish("bind login");
    let (code, out, err) = b.exec(&[]);
    assert_eq!(code, 0, "{out}\n{err}");
    let state = b.env.project.state();
    assert!(
        !state.join(cylinder::secrets::serials::FILE).exists(),
        "the serial is kept in the Keychain root"
    );
    let manifest =
        cylinder::secrets::manifest::Manifest::parse(&b.env.text(".cylinder/secrets.manifest"))
            .unwrap();
    let delivered = b
        .audit()
        .into_iter()
        .find(|(a, _, _)| a == "exec.bound.delivered")
        .expect("audited");
    assert_eq!(delivered.2["serial"], manifest.serial);

    // The origin cannot be reached: cy would read the last fetched commit, so it refuses.
    let away = b.env.root().join("origin-away");
    std::fs::rename(&b.env.project.origin, &away).unwrap();
    let (code, out, err) = b.exec(&[]);
    std::fs::rename(&away, &b.env.project.origin).unwrap();
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(out.is_empty(), "the program never ran: {out}");
    assert!(err.contains("refusing `cy exec`"), "{err}");
    assert!(err.contains("may be out of date"), "{err}");

    // The owner signs again (the next serial); the box accepts it, then refuses the old one.
    let old = [
        ".cylinder/secrets.manifest",
        ".cylinder/secrets.manifest.sig",
    ]
    .map(|p| (p, b.env.text(p)));
    let report = b.env.owner(&["secret", "sign"], None);
    assert_eq!(report["serial"], manifest.serial + 1, "{report}");
    b.env.publish("sign again");
    let (code, out, err) = b.exec(&[]);
    assert_eq!(code, 0, "{out}\n{err}");
    for (path, text) in &old {
        std::fs::write(b.env.work().join(path), text).unwrap();
    }
    b.env.publish("put the old manifest back");
    let (code, out, err) = b.exec(&[]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(out.is_empty(), "the program never ran: {out}");
    assert!(err.contains("rollback refused"), "{err}");
}

#[test]
fn a_changed_or_unhardened_program_is_refused() {
    if skip() {
        return;
    }
    let b = Box::new();
    // A program without the hardened runtime is never bound.
    let plain = b.bin.path().join("plain");
    std::fs::copy(probe(), &plain).unwrap();
    let pass = b.env.root().join("passphrase");
    let (code, _, err) = b.cy(
        None,
        &[
            "bind",
            "add",
            "login",
            "--program",
            plain.to_str().unwrap(),
            "--secret",
            "agent/password",
            "--passphrase-file",
            pass.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("hardened runtime"), "{err}");
    // Nor is a hardened program a debugger may attach to (get-task-allow).
    let debuggable = b.bin.path().join("debuggable");
    let plist = b.bin.path().join("get-task-allow.plist");
    std::fs::write(
        &plist,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \
         \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict><key>com.apple.security.get-task-allow</key><true/>\
         </dict></plist>\n",
    )
    .unwrap();
    std::fs::copy(probe(), &debuggable).unwrap();
    let (ok, out) = run(
        "/usr/bin/codesign",
        &[
            "-f",
            "-s",
            "-",
            "-o",
            "runtime",
            "--entitlements",
            plist.to_str().unwrap(),
            debuggable.to_str().unwrap(),
        ],
    );
    assert!(ok, "{out}");
    let (code, _, err) = b.cy(
        None,
        &[
            "bind",
            "add",
            "login",
            "--program",
            debuggable.to_str().unwrap(),
            "--secret",
            "agent/password",
            "--passphrase-file",
            pass.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("get-task-allow"), "{err}");

    b.bind(&b.helper());
    b.env.publish("bind login");
    let approved = cdhash(&b.helper());
    // The same path now holds a changed build (another cdhash).
    hardened(&probe(), &b.bin.path().join("changed"), "changed-build");
    std::fs::rename(b.bin.path().join("changed"), b.helper()).unwrap();
    let changed = cdhash(&b.helper());
    assert_ne!(changed, approved);
    let (code, out, err) = b.exec(&[]);
    assert_eq!(code, 4, "{out}\n{err}");
    assert!(out.is_empty(), "the program never ran: {out}");
    assert!(
        err.contains(&format!(
            "program changed: cdhash {changed}, approved {approved}"
        )),
        "{err}"
    );
    // A different program altogether (a system binary) at that path.
    std::fs::remove_file(b.helper()).unwrap();
    std::fs::copy("/bin/cat", b.helper()).unwrap();
    let (code, out, err) = b.exec(&[]);
    assert_eq!(code, 4, "{out}\n{err}");
    assert!(err.contains("program changed"), "{err}");
    let audit = b.audit();
    let refused = audit
        .iter()
        .filter(|(a, _, _)| a == "exec.bound.refused")
        .count();
    assert_eq!(refused, 2);
    assert!(!audit.iter().any(|(a, _, _)| a == "exec.bound.delivered"));
}

#[test]
fn dyld_injection_is_blocked() {
    if skip() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("inject.c");
    std::fs::write(
        &src,
        "#include <unistd.h>\n__attribute__((constructor)) static void hit(void) \
         { write(1, \"INJECTED\\n\", 9); }\n",
    )
    .unwrap();
    let dylib = dir.path().join("inject.dylib");
    let (ok, out) = run(
        "/usr/bin/cc",
        &[
            "-dynamiclib",
            "-o",
            dylib.to_str().unwrap(),
            src.to_str().unwrap(),
        ],
    );
    assert!(ok, "{out}");
    let dylib = dylib.to_str().unwrap();
    let inject = |program: &Path| {
        let out = Command::new(program)
            .env("DYLD_INSERT_LIBRARIES", dylib)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains("INJECTED")
    };
    // The probe as cargo linked it can be injected; the hardened copy cannot.
    assert!(inject(&probe()), "the test dylib works");
    let hard = dir.path().join("helper");
    hardened(&probe(), &hard, "exec-probe");
    assert!(
        !inject(&hard),
        "the hardened runtime blocks DYLD_INSERT_LIBRARIES"
    );

    // `cy exec` gives the program a fixed environment, so DYLD_* never reaches it either (see
    // the first test); `cy` itself is hardened by its nix build, checked there.
}

#[test]
fn an_updated_cy_waits_for_the_owner() {
    if skip() {
        return;
    }
    let b = Box::new();
    b.bind(&b.helper());
    b.env.publish("bind login");
    // A rebuilt cy: same code, another cdhash. It cannot read the root, and nothing prompts.
    let updated = b.bin.path().join("cy-updated");
    std::fs::copy(env!("CARGO_BIN_EXE_cy"), &updated).unwrap();
    let (ok, out) = run(
        "/usr/bin/codesign",
        &[
            "-f",
            "-s",
            "-",
            "-i",
            "cy-updated",
            updated.to_str().unwrap(),
        ],
    );
    assert!(ok, "{out}");
    let (code, out, _) = b.cy(Some(&updated), &["keychain", "status", "--json"]);
    assert_ne!(code, 0);
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["root"], "untrusted", "{status}");
    let (code, out, err) = b.cy(Some(&updated), &["exec", "acme/app", "login"]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(err.contains("cy keychain trust"), "{err}");
    let (code, _, err) = b.cy(Some(&updated), &["keychain", "trust"]);
    assert_eq!(code, 3, "no terminal, no prompt: {err}");

    // The current cy rewrites the item so only it is trusted (no prompt: it can read it).
    let (code, out, err) = b.cy(None, &["keychain", "trust", "--json"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let acl = b.keychain.acl();
    let cy_hash = cdhash(Path::new(env!("CARGO_BIN_EXE_cy")));
    assert_eq!(acl.matches("cdhash H\"").count(), 1, "{acl}");
    assert!(acl.contains(&cy_hash), "{acl}");
    let (code, out, err) = b.exec(&[]);
    assert_eq!(code, 0, "{out}\n{err}");
}

/// Without the test override the cargo-linked `cy` refuses every command that makes the
/// Keychain trust it or hands it bound secrets, before it touches anything, and doctor reports
/// it as a problem on a box that relies on it.
#[test]
fn an_unhardened_cy_refuses_and_doctor_reports_it() {
    if skip() {
        return;
    }
    let b = Box::new();
    b.bind(&b.helper());
    b.env.publish("bind login");
    let acl = b.keychain.acl();
    let kc = b.keychain.path.to_str().unwrap().to_owned();
    let pass = b.env.root().join("passphrase");
    let pass = pass.to_str().unwrap();
    let helper = b.helper();
    let helper = helper.to_str().unwrap();
    let refused: [(&str, Vec<&str>); 6] = [
        (
            "cy keychain init",
            vec!["keychain", "init", "--keychain", &kc],
        ),
        (
            "cy keychain migrate",
            vec!["keychain", "migrate", "--keychain", &kc],
        ),
        ("cy keychain trust", vec!["keychain", "trust"]),
        ("cy exec", vec!["exec", "acme/app", "login"]),
        (
            "cy bind add",
            vec![
                "bind",
                "add",
                "other",
                "--program",
                helper,
                "--secret",
                "agent/other",
                "--passphrase-file",
                pass,
            ],
        ),
        (
            "cy bind remove",
            vec!["bind", "remove", "login", "--passphrase-file", pass],
        ),
    ];
    for (action, args) in refused {
        let (code, out, err) = b.cy_with(None, &[STRICT], &args, false);
        assert_eq!(code, 1, "{action}: {out}\n{err}");
        assert!(
            err.contains(&format!("refusing `{action}`: this cy (")),
            "{action}: {err}"
        );
        assert!(err.contains("lacks the hardened runtime"), "{err}");
        assert!(err.contains("scripts/sign-macos.sh"), "{err}");
    }
    // Nothing ran: the Keychain item is untouched, the binding is still there, nothing was
    // delivered.
    assert_eq!(b.keychain.acl(), acl);
    assert!(
        std::fs::read_dir(b.results.path())
            .unwrap()
            .next()
            .is_none(),
        "the probe ran"
    );
    let (code, out, err) = b.exec(&[]);
    assert_eq!(code, 0, "the override still runs it: {out}\n{err}");

    let (code, out, _) = b.cy_with(None, &[STRICT], &["doctor", "--offline", "--json"], false);
    assert_eq!(code, 1, "{out}");
    let doctor: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(doctor["healthy"], false, "{doctor}");
    assert_eq!(doctor["cy"]["hardened"], false, "{doctor}");
    assert_eq!(
        doctor["cy"]["cdhash"].as_str(),
        Some(cdhash(Path::new(env!("CARGO_BIN_EXE_cy"))).as_str())
    );
    assert!(
        doctor["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().starts_with("this cy is not hardened")),
        "{doctor}"
    );
    let (_, text, _) = b.cy_with(None, &[STRICT], &["doctor", "--offline"], false);
    assert!(
        text.contains("\ncy: not hardened (this cy lacks the hardened runtime"),
        "{text}"
    );
}

/// The same `cy`, signed the way `scripts/sign-macos.sh` signs it (ad hoc, hardened runtime),
/// passes its own check without the override.
#[test]
fn a_hardened_cy_passes_its_own_check() {
    if skip() {
        return;
    }
    let b = Box::new();
    let hard = b.bin.path().join("cy");
    hardened(Path::new(env!("CARGO_BIN_EXE_cy")), &hard, "cy");
    let (ok, out) = run(hard.to_str().unwrap(), &["--version"]);
    assert!(
        ok,
        "the hardened cy does not start (library validation refuses a non-system dylib?): {out}"
    );
    let (_, out, _) = b.cy_with(
        Some(&hard),
        &[STRICT],
        &["doctor", "--offline", "--json"],
        false,
    );
    let doctor: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(doctor["cy"]["hardened"], true, "{doctor}");
    assert_eq!(doctor["cy"]["problem"], Value::Null, "{doctor}");
    assert_eq!(
        doctor["cy"]["cdhash"].as_str(),
        Some(cdhash(&hard).as_str())
    );
    // Not refused: it gets as far as the Keychain, which does not trust its cdhash yet and
    // has no terminal to ask (exit 3).
    let (code, _, err) = b.cy_with(Some(&hard), &[STRICT], &["keychain", "trust"], false);
    assert_eq!(code, 3, "{err}");
    assert!(!err.contains("refusing"), "{err}");
}

/// A same-user program swaps the root item for one any program can read, between `cy` loading
/// the root and saving it (as `cy bind add` does when it pins). The save must not write the
/// identity into the swapped item: it creates a fresh item trusted only by this program.
#[test]
fn a_swapped_item_never_receives_the_root() {
    use cylinder::secrets::root::{self, Pin, State};
    if skip() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let keychain = Keychain::new(tmp.path());
    let state = tmp.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    // The ed25519 base point: a valid public key, nothing signs with it here.
    let owner = "5866666666666666666666666666666666666666666666666666666666666666";
    let done = root::migrate(&state, Some(keychain.path.clone()), owner, None).unwrap();
    let State::Ready(mut loaded) = root::load(&state).unwrap() else {
        panic!("the migrated root does not load");
    };
    let kc = keychain.path.to_str().unwrap();
    let account = done.account.clone();

    // The swap: delete cy's item, create one with the same name that any program may read.
    assert!(
        cylinder_sys::keychain::Keychain::open(&keychain.path)
            .unwrap()
            .delete(root::SERVICE, &account)
            .unwrap()
    );
    let (ok, out) = run(
        "/usr/bin/security",
        &[
            "add-generic-password",
            "-s",
            root::SERVICE,
            "-a",
            &account,
            "-l",
            "planted",
            "-w",
            "planted",
            "-A",
            kc,
        ],
    );
    assert!(ok, "{out}");

    loaded
        .bound
        .entry("acme/app".to_owned())
        .or_default()
        .insert(
            "login".to_owned(),
            Pin {
                cdhash: "00".repeat(20),
                secrets: std::iter::once("portal-login/password".to_owned()).collect(),
            },
        );
    loaded.save().unwrap();

    // Attributes only (never -w or -g): the planted item is gone, cy's own item replaced it.
    let (ok, attrs) = run(
        "/usr/bin/security",
        &[
            "find-generic-password",
            "-s",
            root::SERVICE,
            "-a",
            &account,
            kc,
        ],
    );
    assert!(ok, "{attrs}");
    assert!(!attrs.contains("planted"), "{attrs}");
    assert!(attrs.contains("cylinder root ("), "{attrs}");
    let acl = keychain.acl();
    assert_eq!(acl.matches("cdhash H\"").count(), 1, "{acl}");
    let State::Ready(again) = root::load(&state).unwrap() else {
        panic!("the saved root does not load");
    };
    assert_eq!(again.identity.recipient(), done.recipient);
    assert!(again.pin("acme/app", "login").is_some());
}

/// `cy keychain migrate` never adopts an item it cannot show it made: without the plain file
/// and the marker it refuses, and an item that matches the plain file is rewritten so only
/// this program can read it, whatever ACL it was planted with.
#[test]
fn migrate_never_adopts_a_planted_item() {
    use cylinder::secrets::identity::Identity;
    use cylinder::secrets::root::{self, State};
    use std::os::unix::fs::PermissionsExt as _;
    if skip() {
        return;
    }
    let owner = "5866666666666666666666666666666666666666666666666666666666666666";
    let tmp = tempfile::tempdir().unwrap();
    let keychain = Keychain::new(tmp.path());
    let kc = keychain.path.to_str().unwrap();
    let plant = |state: &Path, identity: &Identity| {
        let account = std::path::absolute(state).unwrap().display().to_string();
        let payload = serde_json::json!({
            "version": 1,
            "kind": "cylinder-root",
            "identity": identity.expose(),
            "owner_key": owner,
            "bound": {},
        })
        .to_string();
        let (ok, out) = run(
            "/usr/bin/security",
            &[
                "add-generic-password",
                "-s",
                root::SERVICE,
                "-a",
                &account,
                "-l",
                "planted",
                "-w",
                &payload,
                "-A",
                kc,
            ],
        );
        assert!(ok, "{out}");
        account
    };

    // A fresh box: a planted item with someone else's identity is refused, not adopted.
    let fresh = tmp.path().join("fresh");
    std::fs::create_dir_all(&fresh).unwrap();
    plant(&fresh, &Identity::generate());
    let err = root::migrate(&fresh, Some(keychain.path.clone()), owner, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("never migrated"), "{err}");
    assert!(!fresh.join(root::MARKER_FILE).exists());

    // A box with root/age.key: an item planted with that identity (readable by anyone) is
    // rewritten as this program's own item before the plain file goes.
    let state = tmp.path().join("state");
    std::fs::create_dir_all(state.join("root")).unwrap();
    std::fs::set_permissions(state.join("root"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let identity = Identity::generate();
    let key = state.join("root/age.key");
    std::fs::write(&key, identity.to_file().as_bytes()).unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let account = plant(&state, &identity);
    let done = root::migrate(&state, Some(keychain.path.clone()), owner, None).unwrap();
    assert_eq!(done.recipient, identity.recipient());
    assert!(!key.exists());
    let (ok, attrs) = run(
        "/usr/bin/security",
        &[
            "find-generic-password",
            "-s",
            root::SERVICE,
            "-a",
            &account,
            kc,
        ],
    );
    assert!(ok, "{attrs}");
    assert!(!attrs.contains("planted"), "{attrs}");
    let State::Ready(_) = root::load(&state).unwrap() else {
        panic!("the migrated root does not load");
    };
    // Exactly one trusted program in the whole keychain: this test's own item for `state`
    // (the planted `fresh` item lists no application at all).
    let acl = keychain.acl();
    assert_eq!(acl.matches("cdhash H\"").count(), 1, "{acl}");
}
