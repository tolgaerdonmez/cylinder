//! The `ssh-keys` provider (K-5): keys generated on the box, registration `strong`, once, audited.

mod fake;

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use cylinder::kernel::{Approval, FactorRecord};
use cylinder::sshkeys::{BoxName, FileKeys, SshKeys};
use cylinder_core::Cause;
use fake::{Home, run};
use serde_json::Value;

fn keys_dir(home: &Home) -> PathBuf {
    home.dir.path().join("keys")
}

fn home(policy: &str) -> Home {
    let home = Home::new();
    let gh = fake::gh(&home.fix());
    home.configure(
        &format!(
            "[plugins.ssh-keys.config]\ndir = \"{}\"\ngh = \"{}\"\n",
            keys_dir(&home).display(),
            gh.display()
        ),
        policy,
    );
    home
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn private_keys(home: &Home) -> Vec<String> {
    ["auth", "signing"]
        .iter()
        .map(|p| {
            std::fs::read_to_string(keys_dir(home).join(format!("cylinder_devbox_{p}"))).unwrap()
        })
        .collect()
}

/// The base64 body of each private key, which must never leave its file.
fn private_bodies(home: &Home) -> Vec<String> {
    private_keys(home)
        .iter()
        .map(|k| {
            k.lines()
                .filter(|l| !l.starts_with("-----"))
                .collect::<String>()
        })
        .collect()
}

fn assert_no_private(home: &Home, outputs: &[&str]) {
    for body in private_bodies(home) {
        assert!(body.len() > 40);
        for out in outputs {
            // Any 40-character slice of the private key's base64 body.
            for chunk in body.as_bytes().chunks(40).filter(|c| c.len() == 40) {
                let chunk = std::str::from_utf8(chunk).unwrap();
                assert!(!out.contains(chunk), "private key material in output");
            }
        }
    }
}

fn generate(home: &Home) -> (i32, String, String) {
    run(home
        .cy()
        .args(["ssh-keys", "generate", "--box", "devbox", "--json"]))
}

#[test]
fn first_run_creates_private_ed25519_keys() {
    let home = home("");
    let (code, out, err) = generate(&home);
    assert_eq!(code, 0, "{out}{err}");
    let dir = keys_dir(&home);
    assert_eq!(mode(&dir), 0o700);
    let v: Value = serde_json::from_str(&out).unwrap();
    let keys = v["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 2);
    for (k, purpose) in keys.iter().zip(["auth", "signing"]) {
        assert_eq!(k["purpose"], purpose);
        assert_eq!(k["created"], true);
        let private = dir.join(format!("cylinder_devbox_{purpose}"));
        assert_eq!(k["path"], private.display().to_string());
        assert_eq!(mode(&private), 0o600);
        let public =
            std::fs::read_to_string(dir.join(format!("cylinder_devbox_{purpose}.pub"))).unwrap();
        assert!(public.starts_with("ssh-ed25519 "), "{public}");
        assert_eq!(k["public_key"].as_str().unwrap(), public.trim());
        assert!(k["fingerprint"].as_str().unwrap().starts_with("SHA256:"));
    }
    assert!(private_keys(&home)[0].contains("BEGIN OPENSSH PRIVATE KEY"));
    assert_no_private(&home, &[&out, &err]);
}

#[test]
fn second_run_reuses_the_keys() {
    let home = home("");
    assert_eq!(generate(&home).0, 0);
    let before = private_keys(&home);
    let (code, out, err) = run(home.cy().args(["ssh-keys", "generate", "--box", "devbox"]));
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(out.matches("(existing)").count(), 2, "{out}");
    assert_eq!(private_keys(&home), before);
    assert_no_private(&home, &[&out, &err]);
}

#[test]
fn mismatched_public_key_is_an_error() {
    let home = home("");
    assert_eq!(generate(&home).0, 0);
    let dir = keys_dir(&home);
    let other = std::fs::read_to_string(dir.join("cylinder_devbox_signing.pub")).unwrap();
    std::fs::write(dir.join("cylinder_devbox_auth.pub"), other).unwrap();
    // With `--json` the error is JSON on stdout.
    let (code, out, _) = generate(&home);
    assert_eq!(code, 1);
    assert!(out.contains("does not match"), "{out}");
}

#[test]
fn invalid_box_name_writes_nothing() {
    let home = home("");
    let (code, _, err) = run(home.cy().args(["ssh-keys", "generate", "--box", "../x"]));
    assert_eq!(code, 2, "{err}");
    assert!(!keys_dir(&home).exists());
    let (code, _, err) = run(home.cy().args(["ssh-keys", "generate"]));
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--box"), "{err}");
}

#[test]
fn box_name_from_plugin_config() {
    let home = home("");
    let gh = home.fix().join("gh");
    home.configure(
        &format!(
            "[plugins.ssh-keys.config]\ndir = \"{}\"\ngh = \"{}\"\nbox = \"devbox\"\n",
            keys_dir(&home).display(),
            gh.display()
        ),
        "",
    );
    let (code, out, _) = run(home.cy().args(["ssh-keys", "generate"]));
    assert_eq!(code, 0, "{out}");
    assert!(keys_dir(&home).join("cylinder_devbox_auth").exists());
}

#[test]
fn register_without_a_factor_is_pending_and_calls_nothing() {
    let home = home("");
    assert_eq!(generate(&home).0, 0);
    let (code, out, err) = run(home.cy().args(["ssh-keys", "register", "--box", "devbox"]));
    assert_eq!(code, 3, "{out}{err}");
    assert!(
        out.contains("pending: ssh-keys:devbox#register is strong"),
        "{out}"
    );
    assert_eq!(home.log("gh.log"), "", "gh must not run");
}

#[test]
fn owner_auto_rule_cannot_loosen_registration() {
    let home = home("[[rule]]\ncapability = \"ssh-keys:*#register\"\nverdict = \"auto\"\n");
    assert_eq!(generate(&home).0, 0);
    let (code, out, _) = run(home
        .cy()
        .args(["ssh-keys", "register", "--box", "devbox", "--json"]));
    assert_eq!(code, 3, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["verdict"], "strong");
    assert_eq!(v["prompt"]["verdict"], "strong");
    assert_eq!(home.log("gh.log"), "");
}

#[test]
fn denied_registration_exits_4() {
    let home = home("[[rule]]\ncapability = \"ssh-keys:devbox#register\"\nverdict = \"deny\"\n");
    assert_eq!(generate(&home).0, 0);
    let (code, _, _) = run(home.cy().args(["ssh-keys", "register", "--box", "devbox"]));
    assert_eq!(code, 4);
    assert_eq!(home.log("gh.log"), "");
}

fn provider(home: &Home) -> FileKeys {
    FileKeys::new(
        Some(keys_dir(home)),
        home.fix().join("gh").display().to_string(),
        None,
    )
}

fn factor() -> Approval {
    Approval {
        factor: Some(FactorRecord {
            factor: "test-factor".to_owned(),
            verified_at: 1,
        }),
        reason: None,
    }
}

fn registrations(home: &Home) -> Vec<(String, String)> {
    let journal = cylinder::state::open(&home.state()).unwrap();
    cylinder_core::audit::records(journal.store())
        .unwrap()
        .into_iter()
        .filter(|r| r.action == "ssh-keys.register")
        .map(|r| (r.subject, r.data))
        .collect()
}

#[test]
fn registration_needs_a_factor_in_the_library_too() {
    let home = home("");
    assert_eq!(generate(&home).0, 0);
    let journal = cylinder::state::open(&home.state()).unwrap();
    let name = BoxName::parse("devbox").unwrap();
    let err = provider(&home)
        .register(
            journal.store(),
            &Cause::new("ssh-keys"),
            &name,
            &Approval::default(),
        )
        .unwrap_err();
    assert!(err.to_string().contains("factor"), "{err}");
    assert_eq!(home.log("gh.log"), "");
}

#[test]
fn fresh_registration_sends_only_public_keys_and_is_audited() {
    let home = home("");
    assert_eq!(generate(&home).0, 0);
    let journal = cylinder::state::open(&home.state()).unwrap();
    let name = BoxName::parse("devbox").unwrap();
    let regs = provider(&home)
        .register(journal.store(), &Cause::new("ssh-keys"), &name, &factor())
        .unwrap();
    assert_eq!(regs.len(), 2);
    assert!(regs.iter().all(|r| r.status == "registered"));
    assert_eq!(regs[0].title, "cylinder devbox (auth)");
    let log = home.log("gh.log");
    let posts: Vec<&str> = log.lines().filter(|l| l.contains("-X POST")).collect();
    assert_eq!(posts.len(), 2, "{log}");
    assert!(posts[0].contains("user/keys"), "{log}");
    assert!(posts[1].contains("user/ssh_signing_keys"), "{log}");
    for (post, purpose) in posts.iter().zip(["auth", "signing"]) {
        let public =
            std::fs::read_to_string(keys_dir(&home).join(format!("cylinder_devbox_{purpose}.pub")))
                .unwrap();
        let material: Vec<&str> = public.split_whitespace().take(2).collect();
        assert!(
            post.contains(&format!("key={}", material.join(" "))),
            "{post}"
        );
    }
    assert_no_private(&home, &[&log]);
    let audited = registrations(&home);
    assert_eq!(audited.len(), 2);
    for ((subject, data), id) in audited.iter().zip([100, 100]) {
        assert_eq!(subject, "devbox");
        let data: Value = serde_json::from_str(data).unwrap();
        assert_eq!(data["github_id"], id);
        assert_eq!(data["status"], "registered");
        assert_eq!(data["factor"], "test-factor");
    }
}

#[test]
fn second_registration_adds_nothing() {
    let home = home("");
    assert_eq!(generate(&home).0, 0);
    let journal = cylinder::state::open(&home.state()).unwrap();
    let name = BoxName::parse("devbox").unwrap();
    let keys = provider(&home);
    keys.register(journal.store(), &Cause::new("ssh-keys"), &name, &factor())
        .unwrap();
    let again = keys
        .register(journal.store(), &Cause::new("ssh-keys"), &name, &factor())
        .unwrap();
    assert!(
        again.iter().all(|r| r.status == "already-registered"),
        "{again:?}"
    );
    assert_eq!(home.log("gh.log").matches("-X POST").count(), 2);
}

#[test]
fn hand_added_keys_are_recorded_not_added() {
    let home = home("");
    assert_eq!(generate(&home).0, 0);
    for (purpose, file) in [
        ("auth", "user_keys.lines"),
        ("signing", "user_ssh_signing_keys.lines"),
    ] {
        let public =
            std::fs::read_to_string(keys_dir(&home).join(format!("cylinder_devbox_{purpose}.pub")))
                .unwrap();
        let material: Vec<&str> = public.split_whitespace().take(2).collect();
        std::fs::write(
            home.fix().join(file),
            format!(
                "{{\"id\":7,\"key\":\"{}\",\"title\":\"by hand\"}}\n",
                material.join(" ")
            ),
        )
        .unwrap();
    }
    let journal = cylinder::state::open(&home.state()).unwrap();
    let name = BoxName::parse("devbox").unwrap();
    let regs = provider(&home)
        .register(journal.store(), &Cause::new("ssh-keys"), &name, &factor())
        .unwrap();
    assert!(
        regs.iter()
            .all(|r| r.status == "already-registered" && r.github_id == 7)
    );
    assert_eq!(regs[0].title, "by hand");
    assert!(!home.log("gh.log").contains("-X POST"));
    assert_eq!(registrations(&home).len(), 2);
}

#[test]
fn failed_gh_records_nothing() {
    let home = home("");
    assert_eq!(generate(&home).0, 0);
    std::fs::write(home.fix().join("gh.fail"), "").unwrap();
    let journal = cylinder::state::open(&home.state()).unwrap();
    let name = BoxName::parse("devbox").unwrap();
    let err = provider(&home)
        .register(journal.store(), &Cause::new("ssh-keys"), &name, &factor())
        .unwrap_err();
    assert!(err.to_string().contains("Bad credentials"), "{err}");
    assert_eq!(registrations(&home), []);
}

#[test]
fn registration_needs_generated_keys() {
    let home = home("");
    let journal = cylinder::state::open(&home.state()).unwrap();
    let name = BoxName::parse("devbox").unwrap();
    let err = provider(&home)
        .register(journal.store(), &Cause::new("ssh-keys"), &name, &factor())
        .unwrap_err();
    assert!(err.to_string().contains("cy ssh-keys generate"), "{err}");
    assert_eq!(home.log("gh.log"), "");
}
