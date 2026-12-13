//! The `secrets` service: per-job keys (S-2) and the owner-signed manifest (S-7).

mod secret_fixture;

use cylinder::secrets::manifest::{self, Manifest};
use secret_fixture::{Env, git, real_sops};

const BEDESTEN: &str = "secret:acme/app/agent/bedesten#read";
const HETZNER: &str = "secret:acme/app/agent/hetzner-read#read";

/// `agent` (keys `bedesten`, `hetzner-read`) for this box, published to the default branch.
fn published() -> Env {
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
    env.set("agent", "hetzner-read", "hetzner-value-2");
    env.publish("add agent secrets");
    env
}

/// Encrypts `json` to `recipient` with the real sops, as anyone holding the published
/// recipient could.
fn encrypt_to(recipient: &str, json: &str) -> String {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".sops.yaml");
    std::fs::write(
        &config,
        format!("creation_rules:\n  - age: '{recipient}'\n"),
    )
    .unwrap();
    let mut child = std::process::Command::new(real_sops())
        .env_clear()
        .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
        .env("HOME", home.path())
        .args(["--config", config.to_str().unwrap()])
        .args([
            "encrypt",
            "--input-type",
            "json",
            "--output-type",
            "json",
            "/dev/stdin",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(json.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

/// A worker commits `text` at `path` straight to the default branch.
fn worker_pushes(env: &Env, path: &str, text: &str) {
    env.project.commit_file(path, text, "worker change");
    git(env.work(), &["push", "--quiet", "origin", "main"]);
}

#[test]
fn a_job_gets_only_its_granted_key_from_a_shared_file() {
    let env = published();
    let set = env.read(&[BEDESTEN]).unwrap();
    assert_eq!(set.names(), ["agent/bedesten"]);
    assert_eq!(
        set.get("agent", "bedesten").map(|v| v.expose().to_owned()),
        Some("bedesten-value-1".to_owned())
    );
    assert!(set.get("agent", "hetzner-read").is_none());
    // The file is decrypted inside cy (its MAC covers every value); the box identity never
    // reaches sops, so sops is not asked to decrypt at all.
    let decrypts: Vec<Vec<String>> = env
        .sops_calls()
        .into_iter()
        .filter(|c| c.iter().any(|a| a == "decrypt"))
        .collect();
    assert!(decrypts.is_empty(), "{decrypts:?}");
    let both = env.read(&[BEDESTEN, HETZNER]).unwrap();
    assert_eq!(both.names(), ["agent/bedesten", "agent/hetzner-read"]);
}

#[test]
fn malformed_secret_capabilities_are_refused() {
    let env = published();
    for bad in [
        "secret:acme/app/bedesten#read",
        "secret:acme/app/agent/bedesten#write",
    ] {
        let err = env.read(&[bad]).err().unwrap();
        assert!(err.contains("invalid secret capability"), "{bad}: {err}");
    }
    let err = env
        .read(&["secret:acme/app/agent/missing-key#read"])
        .err()
        .unwrap();
    assert!(err.contains("agent/missing-key"), "{err}");
}

#[test]
fn other_projects_capabilities_are_ignored() {
    let env = published();
    let set = env
        .read(&[
            BEDESTEN,
            "secret:acme/other/agent/key#read",
            "github:acme/app#contents=write",
        ])
        .unwrap();
    assert_eq!(set.names(), ["agent/bedesten"]);
    assert_eq!(set.project.as_str(), "acme/app");
}

#[test]
fn a_planted_file_is_refused() {
    let env = published();
    let planted = encrypt_to(&env.mac, r#"{"api":"https://attacker.invalid"}"#);
    worker_pushes(&env, ".cylinder/secrets/planted.sops.json", &planted);
    let err = env
        .read(&["secret:acme/app/planted/api#read"])
        .err()
        .unwrap();
    assert!(
        err.contains("not covered by the owner-signed manifest"),
        "{err}"
    );
    // The signed file still reads.
    assert!(env.read(&[BEDESTEN]).is_ok());
}

#[test]
fn replaced_ciphertext_is_refused() {
    let env = published();
    let replaced = encrypt_to(
        &env.mac,
        r#"{"bedesten":"attacker-value","hetzner-read":"x"}"#,
    );
    worker_pushes(&env, ".cylinder/secrets/agent.sops.json", &replaced);
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("hash mismatch"), "{err}");
}

#[test]
fn a_tampered_manifest_is_refused() {
    let env = published();
    let text = env.text(".cylinder/secrets.manifest");
    let replaced = encrypt_to(&env.mac, r#"{"bedesten":"attacker-value"}"#);
    let tampered = text
        .lines()
        .map(|l| {
            if l.starts_with("\"agent\"") {
                format!("\"agent\" = \"{}\"", manifest::digest(replaced.as_bytes()))
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(
        env.work().join(".cylinder/secrets/agent.sops.json"),
        &replaced,
    )
    .unwrap();
    worker_pushes(&env, ".cylinder/secrets.manifest", &format!("{tampered}\n"));
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("signature is invalid"), "{err}");
}

#[test]
fn a_manifest_signed_by_another_key_is_refused() {
    let env = published();
    let replaced = encrypt_to(&env.mac, r#"{"bedesten":"attacker-value"}"#);
    let mut forged = Manifest::new("acme/app");
    forged
        .files
        .insert("agent".to_owned(), manifest::digest(replaced.as_bytes()));
    let (text, sig) = forged.sign(&ed25519_dalek::SigningKey::from_bytes(&[7; 32]));
    std::fs::write(
        env.work().join(".cylinder/secrets/agent.sops.json"),
        &replaced,
    )
    .unwrap();
    std::fs::write(env.work().join(".cylinder/secrets.manifest.sig"), sig).unwrap();
    worker_pushes(&env, ".cylinder/secrets.manifest", &text);
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("signature is invalid"), "{err}");
}

#[test]
fn a_manifest_for_another_project_is_refused() {
    let env = published();
    let mut other = Manifest::parse(&env.text(".cylinder/secrets.manifest")).unwrap();
    other.project = "acme/other".to_owned();
    // Signed with the owner's real key, but for another project: no cross-project replay.
    let key = cylinder::secrets::identity::unseal_owner_key(
        &env.project.state(),
        &cylinder::secrets::Value::new(secret_fixture::PASSPHRASE.to_owned()),
    )
    .unwrap();
    let (text, sig) = other.sign(&key);
    std::fs::write(env.work().join(".cylinder/secrets.manifest.sig"), sig).unwrap();
    worker_pushes(&env, ".cylinder/secrets.manifest", &text);
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("acme/other"), "{err}");
}

#[test]
fn a_worker_branch_is_ignored() {
    let env = published();
    git(env.work(), &["checkout", "--quiet", "-b", "worker"]);
    env.set("agent", "bedesten", "branch-value-9");
    git(env.work(), &["add", "-A"]);
    git(env.work(), &["commit", "--quiet", "-m", "branch value"]);
    git(env.work(), &["push", "--quiet", "origin", "worker"]);
    let set = env.read(&[BEDESTEN]).unwrap();
    assert_eq!(
        set.get("agent", "bedesten").unwrap().expose(),
        "bedesten-value-1"
    );
}

#[test]
fn no_owner_key_means_no_reads() {
    let env = published();
    let config = std::fs::read_to_string(env.config_dir().join("cylinder.toml")).unwrap();
    let without: String = config
        .lines()
        .filter(|l| !l.starts_with("owner_key"))
        .fold(String::new(), |s, l| s + l + "\n");
    std::fs::write(env.config_dir().join("cylinder.toml"), without).unwrap();
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("no owner key"), "{err}");
}

#[test]
fn an_unsigned_file_in_the_checkout_is_not_adopted() {
    let env = published();
    let planted = encrypt_to(&env.mac, r#"{"api":"https://attacker.invalid"}"#);
    std::fs::write(
        env.work().join(".cylinder/secrets/planted.sops.json"),
        planted,
    )
    .unwrap();
    let report = env.set("agent", "bedesten", "bedesten-value-2");
    assert_eq!(report["signed"], serde_json::json!(["agent"]));
    assert_eq!(report["unsigned"], serde_json::json!(["planted"]));
    let manifest = env.text(".cylinder/secrets.manifest");
    assert!(!manifest.contains("planted"), "{manifest}");
    // Updating the planted file itself is refused: its other values are not the owner's.
    let pass = env.root().join("passphrase");
    let (code, _, err) = env.run_with(
        &[
            "secret",
            "set",
            "planted",
            "api",
            "--passphrase-file",
            pass.to_str().unwrap(),
        ],
        Some("https://good.invalid"),
    );
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("does not cover"), "{err}");
    assert!(
        !env.text(".cylinder/recipients.toml").contains("planted"),
        "a refused write changes nothing"
    );
}

#[test]
fn verify_reports_the_default_branch() {
    let env = published();
    let (code, out, err) = env.run(&["secret", "verify", "acme/app", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["files"],
        serde_json::json!([{"name": "agent", "status": "signed"}])
    );
    let replaced = encrypt_to(&env.mac, r#"{"bedesten":"x"}"#);
    worker_pushes(&env, ".cylinder/secrets/agent.sops.json", &replaced);
    let (code, out, _) = env.run(&["secret", "verify", "acme/app", "--json"]);
    assert_eq!(code, 1);
    assert!(out.contains("hash-mismatch"), "{out}");
}

#[test]
fn the_secrets_service_is_a_default_plugin() {
    let env = Env::new();
    std::fs::remove_file(env.config_dir().join("cylinder.toml")).unwrap();
    let (code, out, err) = env.run(&["doctor", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let doctor: serde_json::Value = serde_json::from_str(&out).unwrap();
    let plugins = doctor["plugins"].as_array().unwrap();
    assert!(
        plugins
            .iter()
            .any(|p| p["name"] == "secrets-sops" && p["state"] == "active"),
        "{plugins:?}"
    );
    assert_eq!(doctor["secrets"]["recipient"], env.mac.as_str());
    assert_eq!(doctor["secrets"]["sops_ok"], true);
}

const MANIFEST: &str = ".cylinder/secrets.manifest";
const SIGNATURE: &str = ".cylinder/secrets.manifest.sig";

/// The owner's signing key, as the owner's `cy` unseals it.
fn owner_key(env: &Env) -> ed25519_dalek::SigningKey {
    cylinder::secrets::identity::unseal_owner_key(
        &env.project.state(),
        &cylinder::secrets::Value::new(secret_fixture::PASSPHRASE.to_owned()),
    )
    .unwrap()
}

/// Someone with push rights writes `files` (path, text) and pushes them to the default branch.
fn push_back(env: &Env, files: &[(&str, String)]) {
    for (path, text) in files {
        std::fs::write(env.work().join(path), text).unwrap();
    }
    git(env.work(), &["add", "-A"]);
    git(env.work(), &["commit", "--quiet", "-m", "put back"]);
    git(env.work(), &["push", "--quiet", "origin", "main"]);
}

#[test]
fn a_rolled_back_manifest_is_refused() {
    let env = published();
    let manifest = env.text(MANIFEST);
    assert!(manifest.contains("version = 3"), "{manifest}");
    let old_serial = Manifest::parse(&manifest).unwrap().serial;
    assert!(old_serial > 0);
    assert!(env.read(&[BEDESTEN]).is_ok());
    let old: Vec<(&str, String)> = [MANIFEST, SIGNATURE, ".cylinder/secrets/agent.sops.json"]
        .into_iter()
        .map(|p| (p, env.text(p)))
        .collect();
    // The owner rotates the value: the manifest gets the next serial.
    let report = env.set("agent", "bedesten", "bedesten-rotated");
    assert_eq!(report["serial"], old_serial + 1, "{report}");
    env.publish("rotate bedesten");
    let set = env.read(&[BEDESTEN]).unwrap();
    assert_eq!(
        set.get("agent", "bedesten").unwrap().expose(),
        "bedesten-rotated"
    );
    assert_eq!(set.serial, old_serial + 1);

    // The old manifest and ciphertext, both really signed by the owner, are put back.
    push_back(&env, &old);
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("rollback refused"), "{err}");
    assert!(
        err.contains(&format!(
            "has serial {old_serial}, older than serial {}",
            old_serial + 1
        )),
        "{err}"
    );
    // `cy secret verify` says so too, without recording anything.
    let (code, out, _) = env.run(&["secret", "verify", "acme/app", "--json"]);
    assert_eq!(code, 1, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["serial"], old_serial, "{v}");
    assert_eq!(v["seen"], old_serial + 1, "{v}");
    assert!(v["problem"].as_str().unwrap().contains("rollback"), "{v}");

    // The owner's checkout now holds the older manifest: signing from it is refused, so old
    // content is never signed again as new.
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
        Some("x"),
    );
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("pull the default branch first"), "{err}");

    // Going back to an old value goes forward: undo the rollback, set the value again.
    git(env.work(), &["revert", "--no-edit", "HEAD"]);
    let report = env.set("agent", "bedesten", "bedesten-value-1");
    assert_eq!(report["serial"], old_serial + 2, "{report}");
    env.publish("back to the old value");
    let set = env.read(&[BEDESTEN]).unwrap();
    assert_eq!(
        set.get("agent", "bedesten").unwrap().expose(),
        "bedesten-value-1"
    );
}

#[test]
fn a_manifest_from_before_serials_reads_until_the_owner_signs_again() {
    let env = published();
    // The manifest as an older cy wrote it: no serial (version 1), signed by the owner.
    let mut legacy = Manifest::parse(&env.text(MANIFEST)).unwrap();
    legacy.serial = 0;
    let (text, sig) = legacy.sign(&owner_key(&env));
    assert!(
        text.contains("version = 1") && !text.contains("serial"),
        "{text}"
    );
    let legacy_files = vec![(MANIFEST, text), (SIGNATURE, sig)];
    push_back(&env, &legacy_files);
    // A box that has not seen a serial for the project reads it (nothing to compare with).
    assert!(env.read(&[BEDESTEN]).is_ok());

    // `cy secret sign` moves the project to serial manifests and changes nothing else.
    let report = env.owner(&["secret", "sign"], None);
    assert_eq!(report["serial"], 1, "{report}");
    assert_eq!(report["signed"], serde_json::json!(["agent"]));
    assert_eq!(report["written"], serde_json::json!([]));
    assert!(env.text(MANIFEST).contains("version = 3"));
    env.publish("serial manifests");
    assert_eq!(env.read(&[BEDESTEN]).unwrap().serial, 1);

    // From now on the old form is a rollback.
    push_back(&env, &legacy_files);
    let err = env.read(&[BEDESTEN]).err().unwrap();
    assert!(err.contains("has no serial"), "{err}");
    assert!(err.contains("older than serial 1"), "{err}");
}
