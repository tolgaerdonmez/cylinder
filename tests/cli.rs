use std::path::Path;

use assert_cmd::Command;
use cylinder_core::store::now_ms;
use cylinder_core::{Cause, EffectKind};
use serde::{Deserialize, Serialize};

/// A fake secret planted in journal rows; it must never appear in any `cy` output.
const PLANTED: &str = "ghs_PLANTEDfakeSECRET0123456789";

/// An effect kind `cy` has no compensator for.
struct Unknown;

#[derive(Serialize, Deserialize)]
struct Payload {
    installation: u64,
}

#[derive(Serialize, Deserialize)]
struct Handle {
    token: String,
}

impl EffectKind for Unknown {
    const KIND: &'static str = "test.unknown";
    const VERSION: u32 = 1;
    type Payload = Payload;
    type Handle = Handle;
}

fn cy(state: &Path) -> Command {
    let mut cmd = Command::cargo_bin("cy").unwrap();
    cmd.env_clear()
        .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
        .env("CYLINDER_STATE_DIR", state)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default());
    cmd
}

/// Journals one committed effect of a kind `cy` cannot undo, with the planted secret as handle.
fn plant(state: &Path, expires_at: Option<i64>) -> String {
    let journal = cylinder::state::open(state).unwrap();
    let cause = Cause::new("test");
    let fiber = journal
        .open_fiber(
            &cause,
            "grant",
            &serde_json::json!({"name": "g"}),
            expires_at,
        )
        .unwrap();
    let intent = journal
        .intent::<Unknown>(&cause, &fiber, "token", &Payload { installation: 7 })
        .unwrap();
    journal
        .commit::<Unknown>(
            &cause,
            intent,
            &Handle {
                token: PLANTED.to_owned(),
            },
        )
        .unwrap();
    fiber
}

fn assert_no_secret(output: &std::process::Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout.contains(PLANTED), "secret on stdout: {stdout}");
    assert!(!stderr.contains(PLANTED), "secret on stderr: {stderr}");
}

#[test]
fn version_prints_package_version() {
    Command::cargo_bin("cy")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout(format!("cy {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn help_succeeds() {
    Command::cargo_bin("cy")
        .unwrap()
        .arg("--help")
        .assert()
        .success();
}

#[test]
fn doctor_on_fresh_state_is_healthy_and_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let out = cy(&state).args(["doctor", "--json"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["healthy"], true);
    assert!(!state.exists());
    cy(&state).arg("doctor").assert().success();
}

#[test]
fn doctor_reports_missing_compensator() {
    let dir = tempfile::tempdir().unwrap();
    let fiber = plant(dir.path(), None);
    let out = cy(dir.path()).args(["doctor", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_no_secret(&out);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let missing = &json["journal"]["missing_compensators"];
    assert_eq!(missing[0]["kind"], "test.unknown", "{json}");
    assert_eq!(missing[0]["fiber"], fiber.as_str());
    assert_eq!(json["journal"]["audit_records"], 3);
    // The row is still open afterwards.
    let journal = cylinder::state::open(dir.path()).unwrap();
    assert_eq!(journal.report().unwrap().effects.get("open"), Some(&1));

    let text = cy(dir.path()).arg("doctor").output().unwrap();
    assert_eq!(text.status.code(), Some(1));
    assert_no_secret(&text);
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("missing compensator: effect"), "{stdout}");
    assert!(stdout.contains("chain intact"), "{stdout}");
}

#[test]
fn gc_on_fresh_state_is_clean() {
    let dir = tempfile::tempdir().unwrap();
    let out = cy(&dir.path().join("none"))
        .args(["gc", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["clean"], true);
}

#[test]
fn gc_leaves_uncompensatable_effects_open_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    plant(dir.path(), Some(now_ms() - 1));
    let out = cy(dir.path()).args(["gc", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_no_secret(&out);
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        json["gc"]["fibers"][0]["missing"][0], "test.unknown",
        "{json}"
    );
    let text = cy(dir.path()).arg("gc").output().unwrap();
    assert_no_secret(&text);
    assert!(String::from_utf8_lossy(&text.stdout).contains("no compensator for test.unknown"));
    let journal = cylinder::state::open(dir.path()).unwrap();
    assert_eq!(journal.report().unwrap().effects.get("open"), Some(&1));
}

#[test]
fn doctor_reports_a_broken_audit_chain() {
    let dir = tempfile::tempdir().unwrap();
    plant(dir.path(), None);
    {
        let journal = cylinder::state::open(dir.path()).unwrap();
        let conn = journal.store().raw();
        conn.execute_batch("DROP TRIGGER audit_no_update").unwrap();
        conn.execute("UPDATE audit SET plugin = 'someone-else' WHERE seq = 1", [])
            .unwrap();
    }
    let out = cy(dir.path()).arg("doctor").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("audit chain broken at record 1"));
}

#[test]
fn newer_cylinder_tables_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let journal = cylinder::state::open(dir.path()).unwrap();
    journal
        .store()
        .raw()
        .execute("UPDATE app_meta SET value = '2' WHERE key = 'schema'", [])
        .unwrap();
    drop(journal);
    let out = cy(dir.path()).args(["--json", "doctor"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("newer than this build"),
        "{json}"
    );
}
