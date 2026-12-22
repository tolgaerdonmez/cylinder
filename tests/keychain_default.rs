//! keychain-default: a fresh Mac keeps its box identity and owner signing key only in the
//! Keychain root (`cy keychain init`), an existing Mac moves its passphrase-sealed owner key there
//! only on request (`cy keychain migrate --owner-key`), and owner actions on such a box wait for
//! the owner's presence.
//!
//! macOS only. Every test uses its own throwaway keychain file (never the login keychain) and
//! runs `cy` with `CYLINDER_NO_TTY=1` and no terminal, so no Keychain or Touch ID dialog can
//! appear. Set `CYLINDER_SKIP_MACOS_SECURITY_TESTS` to skip them where `security` cannot work.

#![cfg(target_os = "macos")]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

const PASSPHRASE: &str = "correct horse battery staple";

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

/// A throwaway keychain file, unlocked with a test password, deleted on drop.
struct Keychain {
    path: PathBuf,
}

impl Keychain {
    fn new(dir: &Path) -> Self {
        let path = dir.join("cylinder-test.keychain-db");
        let p = path.to_str().unwrap();
        for args in [
            vec!["create-keychain", "-p", "test-only", p],
            vec!["set-keychain-settings", p],
            vec!["unlock-keychain", "-p", "test-only", p],
        ] {
            let (ok, out) = run("/usr/bin/security", &args);
            assert!(ok, "{out}");
        }
        Self { path }
    }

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
        let (_, list) = run("/usr/bin/security", &["list-keychains", "-d", "user"]);
        let list: Vec<String> = list
            .lines()
            .map(|l| l.trim().trim_matches('"').to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        if list.contains(&p) {
            let mut args = vec!["list-keychains", "-d", "user", "-s"];
            args.extend(list.iter().map(String::as_str).filter(|k| *k != p));
            let _ = run("/usr/bin/security", &args);
        }
    }
}

/// A box: state and config directories, a throwaway keychain, a checkout.
struct Mac {
    tmp: tempfile::TempDir,
    keychain: Keychain,
}

impl Mac {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        for d in ["state", "config", "home", "work"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let keychain = Keychain::new(&root);
        let mac = Self { tmp, keychain };
        mac.config("");
        mac
    }

    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.tmp.path()).unwrap()
    }

    fn state(&self) -> PathBuf {
        self.root().join("state")
    }

    fn work(&self) -> PathBuf {
        self.root().join("work")
    }

    fn config(&self, owner_key: &str) {
        let mut text = "box = \"mac\"\n".to_owned();
        if !owner_key.is_empty() {
            text.push_str("\n[plugins.secrets-sops.config]\nowner_key = \"");
            text.push_str(owner_key);
            text.push_str("\"\n");
        }
        std::fs::write(self.root().join("config/cylinder.toml"), text).unwrap();
    }

    fn kc(&self) -> String {
        self.keychain.path.to_str().unwrap().to_owned()
    }

    fn cy_in(&self, dir: &Path, args: &[&str], stdin: Option<&str>) -> (i32, String, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cy"));
        cmd.env_clear()
            .env("CYLINDER_STATE_DIR", self.state())
            .env("CYLINDER_CONFIG_DIR", self.root().join("config"))
            .env("HOME", self.root().join("home"))
            .env("CYLINDER_NO_TTY", "1")
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            // `cy` as cargo links it is not hardened; debug builds may still run `cy keychain`.
            .env("CYLINDER_TEST_ALLOW_UNHARDENED", "1")
            .current_dir(dir)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        if let Some(text) = stdin {
            use std::io::Write as _;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        }
        drop(child.stdin.take());
        let out = child.wait_with_output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn cy(&self, args: &[&str]) -> (i32, String, String) {
        self.cy_in(&self.root(), args, None)
    }

    fn json(&self, args: &[&str]) -> (i32, Value) {
        let mut all = args.to_vec();
        all.push("--json");
        let (code, out, err) = self.cy(&all);
        let v = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{out}\n{err}"));
        (code, v)
    }

    fn status(&self) -> Value {
        self.json(&["keychain", "status"]).1
    }

    fn file(&self, relative: &str) -> PathBuf {
        self.state().join(relative)
    }

    /// A passphrase-sealed owner key, as `cy secret owner-key init` leaves it; returns its public
    /// key and the passphrase file.
    fn sealed_owner_key(&self) -> (String, PathBuf) {
        let public = cylinder::secrets::identity::create_owner_key(
            &self.state(),
            &cylinder::secrets::Value::new(PASSPHRASE.to_owned()),
        )
        .unwrap();
        let pass = self.root().join("passphrase");
        std::fs::write(&pass, format!("{PASSPHRASE}\n")).unwrap();
        (public, pass)
    }
}

const OWNER_FILE: &str = "root/owner-signing.json";
const AGE_FILE: &str = "root/age.key";

#[test]
fn init_puts_both_keys_in_the_keychain_and_asks_for_no_passphrase() {
    if skip() {
        return;
    }
    let mac = Mac::new();
    let (code, v) = mac.json(&["keychain", "init", "--keychain", &mac.kc()]);
    assert_eq!(code, 0, "{v}");
    let owner_key = v["owner_key"].as_str().unwrap().to_owned();
    assert_eq!(owner_key.len(), 64);
    let recipient = v["recipient"].as_str().unwrap().to_owned();
    assert!(recipient.starts_with("age1"), "{v}");
    assert_eq!(v["owner_factor"], "presence");
    assert!(v["hint"].as_str().unwrap().contains(&owner_key));
    assert!(!mac.file(AGE_FILE).exists());
    assert!(!mac.file(OWNER_FILE).exists());
    let s = mac.status();
    assert_eq!(s["root"], "keychain", "{s}");
    assert_eq!(s["owner"], "keychain", "{s}");
    assert_eq!(s["owner_factor"], "presence", "{s}");
    assert_eq!(s["recipient"], recipient.as_str());
    assert!(s["problem"].is_null(), "{s}");
    let marker: Value =
        serde_json::from_str(&std::fs::read_to_string(mac.file("root/keychain.json")).unwrap())
            .unwrap();
    assert_eq!(marker["version"], 2);
    assert_eq!(marker["owner_signing"], true);
    // Only this cy may read the item.
    let acl = mac.keychain.acl();
    assert_eq!(acl.matches("cdhash H\"").count(), 1, "{acl}");

    // The box identity comes from the item.
    let (code, v) = mac.json(&["box", "identity"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["recipient"], recipient.as_str());

    // No second owner key, by init or by owner-key init.
    let (code, _, err) = mac.cy(&["keychain", "init", "--keychain", &mac.kc()]);
    assert_eq!(code, 1, "{err}");
    let (code, _, err) = mac.cy(&["secret", "owner-key", "init"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("Keychain"), "{err}");

    // Re-trusting rewrites the item and keeps the owner key.
    mac.config(&owner_key);
    let (code, out, err) = mac.cy(&["keychain", "trust", "--json"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let s = mac.status();
    assert_eq!(s["owner"], "keychain", "{s}");
    assert!(s["problem"].is_null(), "{s}");

    // Doctor reports the factor and gives no hint to switch.
    let (_, d) = mac.json(&["doctor", "--offline"]);
    assert_eq!(d["owner_factor"], "presence", "{d}");
    assert!(d["owner_hint"].is_null(), "{d}");
}

#[test]
fn init_refuses_an_existing_setup_or_a_planted_item() {
    if skip() {
        return;
    }
    // A plain identity: move it instead.
    let mac = Mac::new();
    let (code, v) = mac.json(&["box", "identity"]);
    assert_eq!(code, 0, "{v}");
    let (code, _, err) = mac.cy(&["keychain", "init", "--keychain", &mac.kc()]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("cy keychain migrate"), "{err}");
    assert!(!mac.file("root/keychain.json").exists());

    // A configured owner key this box does not hold.
    let mac = Mac::new();
    mac.config(&"58".repeat(32));
    let (code, _, err) = mac.cy(&["keychain", "init", "--keychain", &mac.kc()]);
    assert_eq!(code, 1, "{err}");
    assert!(!mac.file("root/keychain.json").exists());

    // An item someone else planted under this state directory's name.
    let mac = Mac::new();
    let account = mac.state().display().to_string();
    let (ok, out) = run(
        "/usr/bin/security",
        &[
            "add-generic-password",
            "-s",
            "cylinder",
            "-a",
            &account,
            "-w",
            "planted",
            "-A",
            &mac.kc(),
        ],
    );
    assert!(ok, "{out}");
    let (code, _, err) = mac.cy(&["keychain", "init", "--keychain", &mac.kc()]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("never"), "{err}");
    assert!(!mac.file("root/keychain.json").exists());
}

#[test]
fn signing_on_a_presence_box_waits_for_the_owner() {
    if skip() {
        return;
    }
    let mac = Mac::new();
    let (code, v) = mac.json(&["keychain", "init", "--keychain", &mac.kc()]);
    assert_eq!(code, 0, "{v}");
    mac.config(v["owner_key"].as_str().unwrap());
    let owner = v["recipient"].as_str().unwrap().to_owned();
    let work = mac.work();
    let (code, out, err) = mac.cy_in(
        &work,
        &["secret", "init", "--project", "acme/app", "--owner", &owner],
        None,
    );
    assert_eq!(code, 0, "{out}\n{err}");
    // No prompt can be shown: exit 3, nothing written or signed.
    let (code, out, err) = mac.cy_in(&work, &["secret", "set", "agent", "token"], Some("v4lue"));
    assert_eq!(code, 3, "{out}\n{err}");
    assert!(err.contains("Touch ID"), "{err}");
    assert!(!work.join(".cylinder/secrets.manifest").exists());
    assert!(!work.join(".cylinder/secrets/agent.sops.json").exists());
    // A passphrase file is refused: this box has no passphrase.
    let pass = mac.root().join("passphrase");
    std::fs::write(&pass, "anything\n").unwrap();
    let (code, _, err) = mac.cy_in(
        &work,
        &[
            "secret",
            "set",
            "agent",
            "token",
            "--passphrase-file",
            pass.to_str().unwrap(),
        ],
        Some("v4lue"),
    );
    assert_eq!(code, 2, "{err}");
    assert!(!work.join(".cylinder/secrets.manifest").exists());
}

#[test]
fn an_existing_mac_moves_its_owner_key_only_when_asked() {
    if skip() {
        return;
    }
    let mac = Mac::new();
    let (public, pass) = mac.sealed_owner_key();
    mac.config(&public);
    let (code, v) = mac.json(&["box", "identity"]);
    assert_eq!(code, 0, "{v}");
    let recipient = v["recipient"].as_str().unwrap().to_owned();

    // Doctor on the passphrase Mac says how to switch, and switches nothing.
    let (_, d) = mac.json(&["doctor", "--offline"]);
    assert_eq!(d["owner_factor"], "passphrase", "{d}");
    assert!(
        d["owner_hint"]
            .as_str()
            .unwrap()
            .contains("cy keychain migrate --owner-key"),
        "{d}"
    );

    // Plain migrate: as before, the owner key stays sealed in its file.
    let (code, v) = mac.json(&["keychain", "migrate", "--keychain", &mac.kc()]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["owner_signing"], false);
    assert_eq!(v["new_identity"], false);
    assert_eq!(v["owner_factor"], "passphrase");
    assert!(mac.file(OWNER_FILE).exists());
    assert!(!mac.file(AGE_FILE).exists());
    let s = mac.status();
    assert_eq!(s["owner"], "file", "{s}");
    assert_eq!(s["owner_factor"], "passphrase", "{s}");

    // A wrong passphrase changes nothing.
    let wrong = mac.root().join("wrong");
    std::fs::write(&wrong, "wrong horse\n").unwrap();
    let (code, _, err) = mac.cy(&[
        "keychain",
        "migrate",
        "--keychain",
        &mac.kc(),
        "--owner-key",
        "--passphrase-file",
        wrong.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{err}");
    assert!(mac.file(OWNER_FILE).exists());
    assert_eq!(mac.status()["owner_factor"], "passphrase");

    // The move: same identity, the key file gone, presence from now on.
    let (code, v) = mac.json(&[
        "keychain",
        "migrate",
        "--keychain",
        &mac.kc(),
        "--owner-key",
        "--passphrase-file",
        pass.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["owner_signing"], true);
    assert_eq!(v["recipient"], recipient.as_str());
    assert_eq!(v["new_identity"], false, "the item's identity stays: {v}");
    assert_eq!(v["owner_key"], public.as_str());
    assert!(v["removed_owner_key"].as_str().is_some(), "{v}");
    assert!(!mac.file(OWNER_FILE).exists());
    let s = mac.status();
    assert_eq!(s["owner"], "keychain", "{s}");
    assert_eq!(s["owner_factor"], "presence", "{s}");
    assert_eq!(s["recipient"], recipient.as_str());
    assert!(s["problem"].is_null(), "{s}");

    // Running it again is harmless and keeps the owner key in the item.
    let again = [
        "keychain",
        "migrate",
        "--keychain",
        &mac.kc(),
        "--owner-key",
    ];
    let (code, v) = mac.json(&again);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["owner_signing"], true);
    assert_eq!(mac.status()["owner"], "keychain");
    let (code, out, _) = mac.cy(&again);
    assert_eq!(code, 0);
    assert!(!out.contains("new identity"), "{out}");
}

#[test]
fn migrate_says_when_the_identity_is_new() {
    if skip() {
        return;
    }
    let mac = Mac::new();
    let (public, _) = mac.sealed_owner_key();
    mac.config(&public);
    assert!(!mac.file(AGE_FILE).exists());
    let (code, out, err) = mac.cy(&["keychain", "migrate", "--keychain", &mac.kc()]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("a new identity was created"), "{out}");
}

#[test]
fn moving_the_owner_key_refuses_a_key_that_is_not_the_configured_one() {
    if skip() {
        return;
    }
    let mac = Mac::new();
    let (_, pass) = mac.sealed_owner_key();
    mac.config(&"58".repeat(32));
    let (code, _, err) = mac.cy(&[
        "keychain",
        "migrate",
        "--keychain",
        &mac.kc(),
        "--owner-key",
        "--passphrase-file",
        pass.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{err}");
    assert!(mac.file(OWNER_FILE).exists());
    assert!(!mac.file("root/keychain.json").exists());
    let perms = std::fs::metadata(mac.file(OWNER_FILE))
        .unwrap()
        .permissions();
    assert_eq!(perms.mode() & 0o777, 0o600);
}
