//! durable-effects: real separate processes.
//!
//! Each test re-runs this test binary with `CY_HARNESS` set; the `harness` test then acts as
//! one `cy`-like process (issue, end, crash, gc) against a shared state directory and exits.

mod common;

use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use cylinder_core::{Cause, Compensation, Journal, JournalOptions, Name, Store};

use common::{FileKind, FilePayload, issue_file, register};

fn harness_journal(dir: &Path) -> Arc<Journal> {
    let store = Arc::new(Store::open(&dir.join("state.db")).unwrap());
    let mut journal = Journal::new(store, common::roots(dir));
    if std::env::var_os("CY_ZERO_LEASE").is_some() {
        journal = journal.with_options(JournalOptions {
            intent_lease: Duration::ZERO,
            claim_lease: Duration::ZERO,
        });
    }
    Arc::new(journal)
}

#[test]
fn harness() {
    let Ok(command) = std::env::var("CY_HARNESS") else {
        return;
    };
    let dir = std::path::PathBuf::from(std::env::var("CY_DIR").unwrap());
    let journal = harness_journal(&dir);
    let cause = Cause::new(format!("harness-{command}"));
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    match command.as_str() {
        "issue" => {
            let fiber = journal
                .open_fiber(&cause, "grant", &serde_json::json!({"name": "g1"}), None)
                .unwrap();
            let roots = common::roots(&dir);
            issue_file(&journal, &fiber, &roots, "a");
            issue_file(&journal, &fiber, &roots, "b");
            println!("FIBER={fiber}");
            // Exit right after issuing: durable effects must stay live.
            std::process::exit(0);
        }
        "end" => {
            register(&journal, Arc::new(AtomicUsize::new(0)), Arc::default());
            let fiber = std::env::var("CY_FIBER").unwrap();
            let report = rt.block_on(journal.dispose_fiber(&cause, &fiber)).unwrap();
            println!("REPORT={}", serde_json::to_string(&report).unwrap());
            std::process::exit(0);
        }
        "gc" => {
            register(&journal, Arc::new(AtomicUsize::new(0)), Arc::default());
            let report = rt.block_on(journal.gc(&cause)).unwrap();
            println!("REPORT={}", serde_json::to_string(&report).unwrap());
            std::process::exit(0);
        }
        "crash-after-effect" => {
            let fiber = journal
                .open_fiber(&cause, "grant", &serde_json::json!({"name": "g2"}), None)
                .unwrap();
            println!("FIBER={fiber}");
            let item = Name::new("a").unwrap();
            let _intent = journal
                .intent::<FileKind>(&cause, &fiber, "file", &FilePayload { item: item.clone() })
                .unwrap();
            let record = journal.fiber(&fiber).unwrap().record;
            let path = common::target(&common::roots(&dir), &record, &item);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "live").unwrap();
            // Killed between the side effect and the commit.
            std::process::abort();
        }
        "crash-during-dispose" => {
            journal.register::<FileKind, _, _>(|c: Compensation<FileKind>| async move {
                let path = common::target(&c.roots, &c.fiber.record, &c.payload.item);
                if c.payload.item.as_str() == "a" {
                    // Killed while compensating the second effect (reverse order: b, then a).
                    std::process::abort();
                }
                std::fs::remove_file(path)?;
                Ok(())
            });
            let fiber = std::env::var("CY_FIBER").unwrap();
            let _ = rt.block_on(journal.dispose_fiber(&cause, &fiber));
            unreachable!("the compensator aborts");
        }
        other => panic!("unknown harness command {other}"),
    }
}

fn run(dir: &Path, command: &str, fiber: Option<&str>, zero_lease: bool) -> Output {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "harness", "--nocapture", "--test-threads=1"]);
    let mut vars = vec![("CY_HARNESS", command.to_owned())];
    vars.push(("CY_DIR", dir.display().to_string()));
    if let Some(fiber) = fiber {
        vars.push(("CY_FIBER", fiber.to_owned()));
    }
    if zero_lease {
        vars.push(("CY_ZERO_LEASE", "1".to_owned()));
    }
    cmd.envs(vars);
    cmd.output().unwrap()
}

fn field(output: &Output, key: &str) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .find_map(|l| l.split_once(key).map(|(_, v)| v))
        .unwrap_or_else(|| panic!("no {key} in {stdout}"))
        .to_owned()
}

fn resource(dir: &Path, grant: &str, item: &str) -> std::path::PathBuf {
    dir.join("resources").join(grant).join(item)
}

#[test]
fn a_issues_b_ends() {
    let dir = tempfile::tempdir().unwrap();
    let a = run(dir.path(), "issue", None, false);
    assert!(a.status.success(), "{a:?}");
    let fiber = field(&a, "FIBER=");
    // `exit 0` right after issuing leaves the resources live.
    assert!(resource(dir.path(), "g1", "a").exists());
    assert!(resource(dir.path(), "g1", "b").exists());
    let b = run(dir.path(), "end", Some(&fiber), false);
    assert!(b.status.success(), "{b:?}");
    let report: serde_json::Value = serde_json::from_str(&field(&b, "REPORT=")).unwrap();
    assert_eq!(report["disposed"], 2, "{report}");
    assert_eq!(report["complete"], true);
    assert!(!resource(dir.path(), "g1", "a").exists());
    assert!(!resource(dir.path(), "g1", "b").exists());
}

#[test]
fn crash_between_intent_and_commit_is_retried_by_gc() {
    let dir = tempfile::tempdir().unwrap();
    let a = run(dir.path(), "crash-after-effect", None, true);
    assert!(!a.status.success(), "the harness must have crashed");
    assert!(resource(dir.path(), "g2", "a").exists());
    let gc = run(dir.path(), "gc", None, true);
    assert!(gc.status.success(), "{gc:?}");
    let report: serde_json::Value = serde_json::from_str(&field(&gc, "REPORT=")).unwrap();
    assert_eq!(report["recovered"], 1, "{report}");
    assert!(!resource(dir.path(), "g2", "a").exists());
}

#[test]
fn crash_during_disposal_is_finished_by_gc() {
    let dir = tempfile::tempdir().unwrap();
    let a = run(dir.path(), "issue", None, true);
    let fiber = field(&a, "FIBER=");
    let crash = run(dir.path(), "crash-during-dispose", Some(&fiber), true);
    assert!(!crash.status.success());
    assert!(
        !resource(dir.path(), "g1", "b").exists(),
        "b was compensated first"
    );
    assert!(
        resource(dir.path(), "g1", "a").exists(),
        "a was interrupted"
    );
    let gc = run(dir.path(), "gc", None, true);
    assert!(gc.status.success(), "{gc:?}");
    let report: serde_json::Value = serde_json::from_str(&field(&gc, "REPORT=")).unwrap();
    assert_eq!(report["resumed"], 1, "{report}");
    assert!(!resource(dir.path(), "g1", "a").exists());
    let journal = harness_journal(dir.path());
    assert_eq!(
        journal.fiber_state(&fiber).unwrap().as_deref(),
        Some("disposed")
    );
}
