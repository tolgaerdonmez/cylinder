//! The sops wrapper (S-3), the box identity (S-5), the owner key and 1Password (S-6), and the
//! planted-secret output check (N-4).

mod secret_fixture;

use std::os::unix::fs::PermissionsExt as _;

use cylinder::secrets::sops;
use secret_fixture::{Env, PLANTED};

const AGENT: &str = ".cylinder/secrets/agent.sops.json";
const BEDESTEN: &str = "secret:acme/app/agent/bedesten#read";

fn with_agent(env: &Env) {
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
}

/// Every regular file under `dir`, recursively.
fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            files(&entry.path(), out);
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
}

#[test]
fn values_never_reach_argv_or_disk_and_config_is_always_explicit() {
    let env = Env::new();
    with_agent(&env);
    let values = ["argv-check-value-1", PLANTED];
    env.set("agent", "first", values[0]);
    env.set("agent", "second", values[1]);
    env.set("prod/deploy", "token", values[0]);
    env.publish("secrets");
    let set = env
        .read(&[
            BEDESTEN.replace("bedesten", "first").as_str(),
            "secret:acme/app/agent/second#read",
        ])
        .unwrap();
    assert_eq!(set.len(), 2);
    let calls = env.sops_calls();
    assert!(calls.len() >= 6, "{calls:?}");
    for call in &calls {
        let at = call.iter().position(|a| a == "--config");
        let config = at.and_then(|i| call.get(i + 1));
        assert!(
            config.is_some_and(|c| c.ends_with(".sops.yaml")),
            "sops call without --config: {call:?}"
        );
        for value in values {
            assert!(
                !call.iter().any(|a| a.contains(value)),
                "a value reached argv: {call:?}"
            );
        }
    }
    let mut all = Vec::new();
    files(env.root(), &mut all);
    for path in all {
        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        for value in values {
            assert!(
                !text.contains(value),
                "{} holds a plaintext value",
                path.display()
            );
        }
    }
}

#[test]
fn sops_runs_with_a_clean_environment() {
    let env = Env::new();
    with_agent(&env);
    let mut cmd = env.cy();
    cmd.args(["secret", "set", "agent", "bedesten", "--json"])
        .arg("--passphrase-file")
        .arg(env.root().join("passphrase"))
        .env("SOPS_AGE_KEY_FILE", env.root().join("owner.key"))
        .env("SOPS_AGE_KEY_CMD", "cat /dev/null")
        .env(
            "SOPS_AGE_SSH_PRIVATE_KEY_FILE",
            "/etc/ssh/ssh_host_ed25519_key",
        )
        .env("XDG_CONFIG_HOME", env.root())
        .write_stdin("bedesten-value-1");
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let envs = env.sops_envs();
    assert_ne!(envs.len(), 0);
    let allowed = [
        "HOME",
        "PATH",
        "XDG_CONFIG_HOME",
        "SOPS_DISABLE_VERSION_CHECK",
        "SOPS_AGE_KEY",
        "PWD",
        "SHLVL",
        "OLDPWD",
        "_",
    ];
    for line in &envs {
        let (names, home) = line.rsplit_once("HOME=").unwrap();
        for name in names.split_whitespace() {
            assert!(allowed.contains(&name), "sops saw `{name}`: {line}");
        }
        assert!(
            !home.trim().starts_with(env.root().to_str().unwrap()),
            "sops got the caller's HOME: {line}"
        );
    }
}

#[test]
fn a_box_cannot_read_a_production_file() {
    let env = Env::new();
    with_agent(&env);
    env.set("prod/deploy", "token", "prod-value-3");
    env.publish("prod");
    let err = env
        .read(&["secret:acme/app/prod/deploy/token#read"])
        .err()
        .unwrap();
    // Decrypted inside cy: no stanza of the file is addressed to this box.
    assert!(err.contains("not encrypted to this box"), "{err}");
}

#[test]
fn a_planted_config_in_a_parent_directory_is_ignored() {
    let env = Env::new();
    with_agent(&env);
    let attacker = cylinder::secrets::identity::Identity::generate();
    std::fs::write(
        env.root().join(".sops.yaml"),
        format!("creation_rules:\n  - age: '{}'\n", attacker.recipient()),
    )
    .unwrap();
    env.set("agent", "bedesten", "bedesten-value-1");
    let info = sops::file_info(&env.text(AGENT)).unwrap();
    let mut expected = vec![env.owner.recipient().to_owned(), env.mac.clone()];
    expected.sort();
    let mut got = info.recipients.clone();
    got.sort();
    assert_eq!(got, expected);
}

#[test]
fn a_missing_sops_is_a_clear_error() {
    let env = Env::new();
    env.configure("");
    let config = std::fs::read_to_string(env.config_dir().join("cylinder.toml")).unwrap();
    let broken: String = config
        .lines()
        .map(|l| {
            if l.starts_with("sops = ") {
                "sops = \"/nonexistent/sops\"".to_owned()
            } else {
                l.to_owned()
            }
        })
        .fold(String::new(), |s, l| s + &l + "\n");
    std::fs::write(env.config_dir().join("cylinder.toml"), broken).unwrap();
    let pass = env.root().join("passphrase");
    let (code, _, err) = env.run_with(
        &[
            "secret",
            "set",
            "agent",
            "bedesten",
            "--passphrase-file",
            pass.to_str().unwrap(),
        ],
        Some("v"),
    );
    assert_eq!(code, 1);
    assert!(
        err.contains("/nonexistent/sops") && err.contains("not found") && err.contains("3.10"),
        "{err}"
    );
    let (_, out, _) = env.run(&["doctor", "--json"]);
    let doctor: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(doctor["secrets"]["sops_ok"], false);
}

#[test]
fn the_box_identity_is_created_once_and_never_printed() {
    let env = Env::new();
    std::fs::remove_dir_all(env.project.state().join("root")).unwrap();
    let (code, first, _) = env.run(&["box", "identity", "--json"]);
    assert_eq!(code, 0);
    let (_, second, _) = env.run(&["box", "identity", "--json"]);
    assert_eq!(first, second);
    let recipient: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert!(recipient["recipient"].as_str().unwrap().starts_with("age1"));
    let (_, text, _) = env.run(&["box", "identity"]);
    for out in [&first, &text] {
        assert!(!out.contains("AGE-SECRET-KEY"), "{out}");
    }
    let path = env.project.state().join("root/age.key");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let dir_mode = std::fs::metadata(path.parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);
}

#[test]
fn a_loose_identity_file_is_refused() {
    let env = Env::new();
    with_agent(&env);
    env.set("agent", "bedesten", "bedesten-value-1");
    env.publish("secrets");
    let path = env.project.state().join("root/age.key");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("mode 644"), "{err}");
}

#[test]
fn the_ssh_host_key_mode_needs_root() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    let env = Env::new();
    with_agent(&env);
    env.set("agent", "bedesten", "bedesten-value-1");
    env.publish("secrets");
    env.configure("identity = \"ssh-host-key\"\n");
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("needs cy to run as root"), "{err}");
}

#[test]
fn without_a_terminal_an_owner_write_is_pending_and_changes_nothing() {
    let env = Env::new();
    with_agent(&env);
    let before = std::fs::read_dir(env.work().join(".cylinder"))
        .unwrap()
        .count();
    let recipients = env.text(".cylinder/recipients.toml");
    let (code, _, err) = env.run_with(&["secret", "set", "agent", "bedesten"], Some("value-1"));
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("passphrase"), "{err}");
    assert_eq!(
        std::fs::read_dir(env.work().join(".cylinder"))
            .unwrap()
            .count(),
        before
    );
    assert_eq!(env.text(".cylinder/recipients.toml"), recipients);
    assert!(!env.work().join(AGENT).exists());
}

#[test]
fn a_wrong_passphrase_changes_nothing() {
    let env = Env::new();
    with_agent(&env);
    let manifest = env.text(".cylinder/secrets.manifest");
    let wrong = env.root().join("wrong");
    std::fs::write(&wrong, "not the passphrase\n").unwrap();
    let (code, _, err) = env.run_with(
        &[
            "secret",
            "set",
            "agent",
            "bedesten",
            "--passphrase-file",
            wrong.to_str().unwrap(),
        ],
        Some("value-1"),
    );
    assert_eq!(code, 1);
    assert!(err.contains("wrong passphrase"), "{err}");
    assert!(!env.work().join(AGENT).exists());
    assert_eq!(env.text(".cylinder/secrets.manifest"), manifest);
}

#[test]
fn owner_key_init_prints_only_the_public_key() {
    let env = Env::new();
    std::fs::remove_file(env.project.state().join("root/owner-signing.json")).unwrap();
    let pass = env.root().join("passphrase");
    let (code, out, err) = env.run(&[
        "secret",
        "owner-key",
        "init",
        "--passphrase-file",
        pass.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let public = v["owner_key"].as_str().unwrap();
    assert_eq!(public.len(), 64);
    let sealed =
        std::fs::read_to_string(env.project.state().join("root/owner-signing.json")).unwrap();
    let sealed: serde_json::Value = serde_json::from_str(&sealed).unwrap();
    assert!(!out.contains(sealed["ciphertext"].as_str().unwrap()));
    let (code, _, _) = env.run(&[
        "secret",
        "owner-key",
        "init",
        "--passphrase-file",
        pass.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "an existing key is never replaced");
    let (code, _, _) = env.run(&["secret", "owner-key", "init"]);
    assert_eq!(code, 1);
}

#[test]
fn box_commands_read_1password_exactly_once() {
    let env = Env::new();
    with_agent(&env);
    env.set("agent", "bedesten", "bedesten-value-1");
    env.set("other", "key", "other-value-1");
    assert_eq!(
        env.op_calls(),
        0,
        "set on a file this box decrypts needs no 1Password"
    );
    env.owner(
        &[
            "box",
            "add",
            "devbox",
            "--recipient",
            env.devbox.recipient(),
            "--file",
            "agent",
            "--file",
            "other",
        ],
        None,
    );
    assert_eq!(env.op_calls(), 1);
    env.owner(&["box", "remove", "devbox"], None);
    assert_eq!(env.op_calls(), 2);
    let log = std::fs::read_to_string(env.root().join("op.log")).unwrap();
    assert!(
        log.lines()
            .all(|l| l == "read --no-newline op://vault/owner/age"),
        "{log}"
    );
}

#[test]
fn jobs_never_reach_1password() {
    let env = Env::new();
    with_agent(&env);
    env.set("agent", "bedesten", "bedesten-value-1");
    env.publish("secrets");
    let before = env.op_calls();
    env.read(&[BEDESTEN]).unwrap();
    env.set("agent", "bedesten", "bedesten-value-2");
    assert_eq!(env.op_calls(), before);
}

#[test]
fn a_wrong_1password_identity_is_refused() {
    let env = Env::new();
    with_agent(&env);
    env.set("agent", "bedesten", "bedesten-value-1");
    let other = cylinder::secrets::identity::Identity::generate();
    std::fs::write(env.root().join("owner.key"), other.to_file().as_bytes()).unwrap();
    let pass = env.root().join("passphrase");
    let (code, _, err) = env.run(&[
        "box",
        "add",
        "devbox",
        "--recipient",
        env.devbox.recipient(),
        "--file",
        "agent",
        "--passphrase-file",
        pass.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    assert!(err.contains("does not match the owner recipient"), "{err}");
}

#[test]
fn owner_writes_are_audited_without_values() {
    let env = Env::new();
    with_agent(&env);
    env.set("agent", "bedesten", "audited-value-1");
    let journal = cylinder::state::open(&env.project.state()).unwrap();
    let records = cylinder_core::audit::records(journal.store()).unwrap();
    let actions: Vec<&str> = records.iter().map(|r| r.action.as_str()).collect();
    assert!(actions.contains(&"secret.init"), "{actions:?}");
    assert!(actions.contains(&"box.add"), "{actions:?}");
    assert!(actions.contains(&"secret.set"), "{actions:?}");
    let all = format!("{records:?}");
    assert!(!all.contains("audited-value-1"));
    assert!(
        cylinder_core::audit::verify(journal.store())
            .unwrap()
            .is_ok()
    );
}
