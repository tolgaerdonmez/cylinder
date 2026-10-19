//! Secret files: layout, per-box recipients, production files and box removal (S-1, S-4).

mod secret_fixture;

use secret_fixture::{Env, decrypt, decrypts, git};

const AGENT: &str = ".cylinder/secrets/agent.sops.json";
const PROD: &str = ".cylinder/secrets/prod/deploy.sops.json";

/// `agent` for mac and devbox with two keys, `prod/deploy` owner-only.
fn populated() -> Env {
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
    env.owner(
        &[
            "box",
            "add",
            "devbox",
            "--recipient",
            env.devbox.recipient(),
            "--file",
            "agent",
        ],
        None,
    );
    env.set("agent", "bedesten", "bedesten-value-1");
    env.set("agent", "hetzner-read", "hetzner-value-2");
    env.set("prod/deploy", "token", "prod-value-3");
    env
}

#[test]
fn boxes_decrypt_the_files_they_are_allowed() {
    let env = populated();
    let agent = env.text(AGENT);
    let prod = env.text(PROD);
    let mac = env.mac_identity();
    assert!(decrypts(&mac, &agent));
    assert!(decrypts(&env.devbox, &agent));
    assert!(decrypts(&env.owner, &agent));
    assert!(
        !decrypts(&mac, &prod),
        "the box must not decrypt the prod file"
    );
    assert!(!decrypts(&env.devbox, &prod));
    assert!(decrypts(&env.owner, &prod));
    let values = decrypt(&env.devbox, &agent);
    assert_eq!(values["bedesten"], "bedesten-value-1");
    assert_eq!(values["hetzner-read"], "hetzner-value-2");
}

#[test]
fn allowing_a_box_on_a_production_file_is_refused() {
    let env = populated();
    let before = env.text(".cylinder/recipients.toml");
    let pass = env.root().join("passphrase");
    let (code, _, err) = env.run(&[
        "secret",
        "allow",
        "prod/deploy",
        "--box",
        "mac",
        "--passphrase-file",
        pass.to_str().unwrap(),
    ]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("production file"), "{err}");
    assert_eq!(env.text(".cylinder/recipients.toml"), before);
    assert!(!decrypts(&env.mac_identity(), &env.text(PROD)));
}

#[test]
fn invalid_names_are_refused() {
    let env = Env::new();
    for (file, key) in [
        ("../escape", "key"),
        ("agent", "a\"b"),
        ("Agent", "k"),
        ("agent", "sops"),
    ] {
        let (code, _, err) = env.run_with(&["secret", "set", file, key], Some("value"));
        assert_eq!(code, 2, "{file} {key}: {err}");
    }
    assert!(!env.work().join(".cylinder/secrets").exists());
}

#[test]
fn recipient_injection_is_refused() {
    let env = Env::new();
    let recipients = env.text(".cylinder/recipients.toml");
    let config = env.text(".cylinder/.sops.yaml");
    let pass = env.root().join("passphrase");
    for bad in [
        "age1x\n  - path_regex: .*",
        "ssh-ed25519 AAAA\n    age: age1evil",
        "age1qqqq,age1evil",
    ] {
        let (code, _, err) = env.run(&[
            "box",
            "add",
            "evil",
            "--recipient",
            bad,
            "--file",
            "agent",
            "--passphrase-file",
            pass.to_str().unwrap(),
        ]);
        assert_eq!(code, 2, "{bad:?}: {err}");
    }
    assert_eq!(env.text(".cylinder/recipients.toml"), recipients);
    assert_eq!(env.text(".cylinder/.sops.yaml"), config);
}

#[test]
fn setting_a_value_never_prints_it_and_list_shows_names_only() {
    let env = populated();
    let (code, out, err) = env.run(&["secret", "list", "--json"]);
    assert_eq!(code, 0, "{err}");
    for value in ["bedesten-value-1", "hetzner-value-2", "prod-value-3"] {
        assert!(!out.contains(value) && !err.contains(value));
    }
    let listing: serde_json::Value = serde_json::from_str(&out).unwrap();
    let agent = listing["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "agent")
        .unwrap();
    assert_eq!(
        agent["keys"],
        serde_json::json!(["bedesten", "hetzner-read"])
    );
    assert_eq!(agent["boxes"], serde_json::json!(["devbox", "mac"]));
    assert_eq!(agent["manifest"], "signed");
    let (_, text, _) = env.run(&["secret", "list"]);
    assert!(!text.contains("bedesten-value-1"));
}

#[test]
fn an_owner_command_writes_only_cylinder_files_and_never_commits() {
    let env = Env::new();
    git(env.work(), &["add", "-A"]);
    git(env.work(), &["commit", "--quiet", "-m", "init secrets"]);
    let head = git(env.work(), &["rev-parse", "HEAD"]);
    env.set("agent", "bedesten", "some-value-123");
    assert_eq!(
        git(env.work(), &["rev-parse", "HEAD"]),
        head,
        "no commit is made"
    );
    let status = git(
        env.work(),
        &["status", "--porcelain", "--untracked-files=all"],
    );
    let mut changed: Vec<&str> = status
        .lines()
        .filter_map(|l| l.split_whitespace().last())
        .collect();
    changed.sort_unstable();
    assert_eq!(
        changed,
        [
            ".cylinder/.sops.yaml",
            ".cylinder/recipients.toml",
            ".cylinder/secrets.manifest",
            ".cylinder/secrets.manifest.sig",
            ".cylinder/secrets/agent.sops.json",
        ]
    );
}

#[test]
fn adding_a_box_lets_it_decrypt_an_existing_file() {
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
    env.set("agent", "bedesten", "bedesten-value-1");
    assert!(!decrypts(&env.devbox, &env.text(AGENT)));
    let report = env.owner(
        &[
            "box",
            "add",
            "devbox",
            "--recipient",
            env.devbox.recipient(),
            "--file",
            "agent",
        ],
        None,
    );
    assert_eq!(report["written"], serde_json::json!(["agent"]));
    assert!(decrypts(&env.devbox, &env.text(AGENT)));
    let (_, out, _) = env.run(&["secret", "list", "--json"]);
    assert!(out.contains("\"manifest\":\"signed\""), "{out}");
}

#[test]
fn removed_box_cannot_decrypt_anything_and_its_values_are_listed() {
    let env = populated();
    let before = decrypt(&env.owner, &env.text(AGENT));
    let lastmodified = |text: &str| {
        let doc: serde_json::Value = serde_json::from_str(text).unwrap();
        doc["sops"]["lastmodified"].clone()
    };
    let old_agent = env.text(AGENT);
    let data_key_before: serde_json::Value = serde_json::from_str(&old_agent).unwrap();
    let report = env.owner(&["box", "remove", "devbox"], None);
    assert_eq!(
        report["rotate"],
        serde_json::json!(["agent/bedesten", "agent/hetzner-read"])
    );
    let agent = env.text(AGENT);
    let prod = env.text(PROD);
    assert!(!decrypts(&env.devbox, &agent));
    assert!(!decrypts(&env.devbox, &prod));
    assert!(decrypts(&env.mac_identity(), &agent));
    assert_eq!(decrypt(&env.owner, &agent), before, "values are kept");
    // The data key was rotated: every value's ciphertext changed, not only the recipients.
    let after: serde_json::Value = serde_json::from_str(&agent).unwrap();
    assert_ne!(after["bedesten"], data_key_before["bedesten"]);
    assert_ne!(lastmodified(&agent), serde_json::Value::Null);
    let recipients = env.text(".cylinder/recipients.toml");
    assert!(!recipients.contains("devbox"), "{recipients}");
    assert!(
        !env.text(".cylinder/.sops.yaml")
            .contains(env.devbox.recipient())
    );
    let (_, out, _) = env.run(&["secret", "list", "--json"]);
    assert!(!out.contains("\"unsigned\""), "{out}");
}
