//! durable-effects: two-phase journaling, disposal, recovery and untrusted rows.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cylinder_core::store::now_ms;
use cylinder_core::{Cause, Compensation, Journal, Name, PluginSpec, Runtime, Store};

use common::{FileKind, FilePayload, issue_file, register};

type Handles = Arc<Mutex<Vec<Option<String>>>>;

fn cause() -> Cause {
    Cause::new("test")
}

fn grant(journal: &Journal, name: &str) -> String {
    journal
        .open_fiber(
            &cause(),
            "grant",
            &serde_json::json!({ "name": name }),
            None,
        )
        .unwrap()
}

fn setup() -> (tempfile::TempDir, Arc<Journal>, Arc<AtomicUsize>, Handles) {
    let dir = tempfile::tempdir().unwrap();
    let journal = common::open(dir.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let handles = Handles::default();
    register(&journal, calls.clone(), handles.clone());
    (dir, journal, calls, handles)
}

fn raw_effect(journal: &Journal, fiber: &str, version: u32, payload: &str) {
    journal
        .store()
        .raw()
        .execute(
            "INSERT INTO effects (fiber_id, kind, version, label, payload, state, attempts, created_at)
             VALUES (?1, 'test.file', ?2, 'forged', ?3, 'open', 0, 0)",
            rusqlite::params![fiber, version, payload],
        )
        .unwrap();
}

#[test]
fn intent_before_effect() {
    let (_dir, journal, _, _) = setup();
    let fiber = grant(&journal, "g");
    journal
        .store()
        .raw()
        .execute_batch(
            "CREATE TRIGGER no_effects BEFORE INSERT ON effects
             BEGIN SELECT RAISE(ABORT, 'disk says no'); END;",
        )
        .unwrap();
    let result = journal.intent::<FileKind>(
        &cause(),
        &fiber,
        "f",
        &FilePayload {
            item: Name::new("a").unwrap(),
        },
    );
    // The caller only performs the side effect after a successful intent.
    assert!(result.is_err());
}

#[tokio::test]
async fn commit_attaches_the_handle_and_disposal_runs_in_reverse() {
    let (dir, journal, calls, handles) = setup();
    let roots = common::roots(dir.path());
    let fiber = grant(&journal, "g");
    let a = issue_file(&journal, &fiber, &roots, "a");
    let b = issue_file(&journal, &fiber, &roots, "b");
    let report = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert!(report.complete, "{report:?}");
    assert_eq!(report.disposed, 2);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *handles.lock().unwrap(),
        [Some("tok-b".to_owned()), Some("tok-a".to_owned())]
    );
    assert!(!a.exists() && !b.exists());
    assert_eq!(
        journal.fiber_state(&fiber).unwrap().as_deref(),
        Some("disposed")
    );
    // Disposing again is a no-op.
    let again = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert!(again.complete && again.disposed == 0);
}

#[tokio::test]
async fn payload_erased() {
    let (dir, journal, _, _) = setup();
    let fiber = grant(&journal, "g");
    issue_file(&journal, &fiber, &common::roots(dir.path()), "a");
    journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    let (payload, handle): (Option<String>, Option<String>) = journal
        .store()
        .raw()
        .query_row("SELECT payload, handle FROM effects", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((payload, handle), (None, None));
}

#[tokio::test]
async fn plugin_unload_leaves_effects_live() {
    let dir = tempfile::tempdir().unwrap();
    let journal = common::open(dir.path());
    let roots = common::roots(dir.path());
    let fiber = grant(&journal, "g");
    let rt = Runtime::new();
    let j = journal.clone();
    let plugin = rt
        .ctx()
        .load(PluginSpec::new("files", move |ctx| {
            let j = j.clone();
            async move {
                j.compensator::<FileKind, _, _>(&ctx, |_c: Compensation<FileKind>| async {
                    Ok(())
                });
                Ok(())
            }
        }))
        .await;
    let path = issue_file(&journal, &fiber, &roots, "a");
    assert!(journal.has_compensator("test.file"));
    plugin.dispose().await;
    assert!(!journal.has_compensator("test.file"));
    assert!(path.exists());
    assert_eq!(
        journal.fiber_state(&fiber).unwrap().as_deref(),
        Some("active")
    );
    let report = journal.report().unwrap();
    assert_eq!(report.effects.get("open"), Some(&1));
    assert_eq!(report.missing_compensators.len(), 1);
    assert_eq!(report.missing_compensators[0].kind, "test.file");
    assert!(!report.healthy());
    // Disposing without a compensator leaves the row open, never dropped.
    let r = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert_eq!(r.missing, ["test.file"]);
    assert!(!r.complete);
    assert_eq!(journal.report().unwrap().effects.get("open"), Some(&1));
}

#[tokio::test]
async fn concurrent_disposal_compensates_once() {
    let dir = tempfile::tempdir().unwrap();
    let roots = common::roots(dir.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let open = |calls: &Arc<AtomicUsize>| {
        let store = Arc::new(Store::open(&dir.path().join("state.db")).unwrap());
        let journal = Journal::new(store, roots.clone());
        let c = calls.clone();
        journal.register::<FileKind, _, _>(move |_| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                Ok(())
            }
        });
        journal
    };
    let (j1, j2) = (open(&calls), open(&calls));
    let fiber = grant(&j1, "g");
    for item in ["a", "b", "c"] {
        issue_file(&j1, &fiber, &roots, item);
    }
    let c = cause();
    let (r1, r2) = tokio::join!(j1.dispose_fiber(&c, &fiber), j2.dispose_fiber(&c, &fiber));
    let (r1, r2) = (r1.unwrap(), r2.unwrap());
    assert_eq!(calls.load(Ordering::SeqCst), 3, "{r1:?} {r2:?}");
    assert!(r1.complete || r2.complete);
}

#[tokio::test]
async fn forged_row_with_a_home_path() {
    let (dir, journal, calls, _) = setup();
    let fiber = grant(&journal, "g");
    raw_effect(&journal, &fiber, 2, r#"{"item":"$HOME/.ssh"}"#);
    raw_effect(&journal, &fiber, 2, r#"{"item":"/Users/someone"}"#);
    let victim = dir.path().join("victim");
    std::fs::write(&victim, "keep").unwrap();
    let report = journal.report().unwrap();
    assert_eq!(report.refused.len(), 2, "{report:?}");
    let r = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert_eq!(r.refused, 2);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "no compensator may see a forged row"
    );
    assert!(victim.exists());
    let report = journal.report().unwrap();
    assert_eq!(report.refused.len(), 2);
    assert!(report.refused.iter().all(|e| e.state == "refused"));
}

#[test]
fn forged_fiber_record_is_refused_on_write() {
    let (_dir, journal, _, _) = setup();
    let err = journal
        .open_fiber(
            &cause(),
            "grant",
            &serde_json::json!({ "name": "~/.ssh" }),
            None,
        )
        .unwrap_err();
    assert!(err.to_string().contains("refused"), "{err}");
}

#[tokio::test]
async fn old_payload_version_upgraded() {
    let (dir, journal, calls, _) = setup();
    let roots = common::roots(dir.path());
    let fiber = grant(&journal, "g");
    let path = issue_file(&journal, &fiber, &roots, "old");
    // Rewrite the row as version 1 did: field `name`.
    journal
        .store()
        .raw()
        .execute(
            "UPDATE effects SET version = 1, payload = '{\"name\":\"old\"}'",
            [],
        )
        .unwrap();
    let r = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert_eq!(r.disposed, 1, "{r:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!path.exists());
}

#[tokio::test]
async fn newer_payload_version_is_refused() {
    let (_dir, journal, calls, _) = setup();
    let fiber = grant(&journal, "g");
    raw_effect(&journal, &fiber, 3, r#"{"item":"x"}"#);
    let r = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert_eq!(r.refused, 1);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn expired_fiber_is_disposed_by_gc() {
    let (dir, journal, _, _) = setup();
    let roots = common::roots(dir.path());
    let live = grant(&journal, "live");
    let expired = journal
        .open_fiber(
            &cause(),
            "grant",
            &serde_json::json!({"name": "old"}),
            Some(now_ms() - 1),
        )
        .unwrap();
    let kept = issue_file(&journal, &live, &roots, "a");
    let gone = issue_file(&journal, &expired, &roots, "a");
    let report = journal.gc(&cause()).await.unwrap();
    assert_eq!(report.expired, 1, "{report:?}");
    assert!(kept.exists() && !gone.exists());
    assert_eq!(
        journal.fiber_state(&live).unwrap().as_deref(),
        Some("active")
    );
}

#[tokio::test]
async fn failing_compensator_stays_retryable() {
    let dir = tempfile::tempdir().unwrap();
    let journal = common::open(dir.path());
    let roots = common::roots(dir.path());
    let attempts = Arc::new(AtomicUsize::new(0));
    let a = attempts.clone();
    journal.register::<FileKind, _, _>(move |_| {
        let n = a.fetch_add(1, Ordering::SeqCst);
        async move {
            if n == 0 {
                Err("GitHub unreachable".into())
            } else {
                Ok(())
            }
        }
    });
    let fiber = grant(&journal, "g");
    issue_file(&journal, &fiber, &roots, "a");
    let first = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert_eq!((first.failed, first.complete), (1, false));
    let report = journal.report().unwrap();
    assert_eq!(report.failed.len(), 1);
    assert_eq!(
        report.failed[0].detail.as_deref(),
        Some("GitHub unreachable")
    );
    let gc = journal.gc(&cause()).await.unwrap();
    assert_eq!(gc.resumed, 1, "{gc:?}");
    assert_eq!(
        journal.fiber_state(&fiber).unwrap().as_deref(),
        Some("disposed")
    );
    assert!(journal.report().unwrap().healthy());
}

#[tokio::test]
async fn abandoned_intent_needs_no_compensation() {
    let (_dir, journal, calls, _) = setup();
    let fiber = grant(&journal, "g");
    let intent = journal
        .intent::<FileKind>(
            &cause(),
            &fiber,
            "f",
            &FilePayload {
                item: Name::new("a").unwrap(),
            },
        )
        .unwrap();
    journal.abandon(&cause(), intent).unwrap();
    let r = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert!(r.complete);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn live_intent_of_another_process_is_not_compensated() {
    let dir = tempfile::tempdir().unwrap();
    let (j1, j2) = (common::open(dir.path()), common::open(dir.path()));
    let calls = Arc::new(AtomicUsize::new(0));
    register(&j2, calls.clone(), Handles::default());
    let fiber = grant(&j1, "g");
    let _intent = j1
        .intent::<FileKind>(
            &cause(),
            &fiber,
            "f",
            &FilePayload {
                item: Name::new("a").unwrap(),
            },
        )
        .unwrap();
    let gc = j2.gc(&cause()).await.unwrap();
    assert_eq!(gc.recovered, 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

/// Older versions name the `tag` columns, so they stay in new and existing databases; what is in
/// them is neither read nor changed.
#[tokio::test]
async fn unused_columns_stay_for_older_versions() {
    let (dir, journal, _, _) = setup();
    let roots = common::roots(dir.path());
    let fiber = grant(&journal, "g");
    let path = issue_file(&journal, &fiber, &roots, "one");
    journal
        .store()
        .raw()
        .execute_batch("UPDATE fibers SET tag = x'00ff'; UPDATE effects SET tag = x'00ff';")
        .unwrap();
    let report = journal.dispose_fiber(&cause(), &fiber).await.unwrap();
    assert!(report.complete, "{report:?}");
    assert!(!path.exists());
    let tags: i64 = journal
        .store()
        .raw()
        .query_row(
            "SELECT (SELECT count(*) FROM fibers WHERE tag = x'00ff')
                  + (SELECT count(*) FROM effects WHERE tag = x'00ff')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tags, 2);
}

/// One `cy run` gives back what it got, and the grant around it goes on.
#[tokio::test]
async fn some_effects_of_a_fiber_are_undone_alone() {
    let (dir, journal, calls, handles) = setup();
    let roots = common::roots(dir.path());
    let fiber = grant(&journal, "g");
    let files: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|item| issue_file(&journal, &fiber, &roots, item))
        .collect();
    let live = journal.live_effects(&fiber).unwrap();
    assert_eq!(live.len(), 3);
    assert_eq!(live[1].payload, serde_json::json!({ "item": "b" }));
    let ids = [live[0].id, live[1].id];
    let report = journal
        .dispose_effects(&cause(), &fiber, &ids, None)
        .await
        .unwrap();
    assert!(report.complete && report.disposed == 2, "{report:?}");
    assert_eq!(
        *handles.lock().unwrap(),
        [Some("tok-b".to_owned()), Some("tok-a".to_owned())]
    );
    assert!(!files[0].exists() && !files[1].exists() && files[2].exists());
    assert_eq!(
        journal.fiber_state(&fiber).unwrap().as_deref(),
        Some("active")
    );
    // Again, or for an effect of another fiber, it does nothing.
    let other = grant(&journal, "h");
    for (fiber, ids) in [(&fiber, ids.to_vec()), (&other, vec![live[2].id])] {
        let again = journal
            .dispose_effects(&cause(), fiber, &ids, None)
            .await
            .unwrap();
        assert!(again.complete && again.disposed == 0, "{again:?}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(files[2].exists());
}

/// An intent of a process that is known to be gone does not have to run out first.
#[tokio::test]
async fn the_intent_of_a_dead_writer_is_undone_at_once() {
    let (dir, journal, _, handles) = setup();
    let fiber = grant(&journal, "g");
    let _ = journal
        .intent::<FileKind>(
            &cause(),
            &fiber,
            "f",
            &FilePayload {
                item: Name::new("a").unwrap(),
            },
        )
        .unwrap();
    let later = common::open(dir.path());
    register(&later, Arc::default(), handles.clone());
    let live = later.live_effects(&fiber).unwrap();
    assert_eq!((live[0].state.as_str(), &live[0].handle), ("intent", &None));
    let ids = [live[0].id];
    let by = cause();
    for (gone, complete) in [
        (None, false),
        (Some(now_ms() - 60_000), false),
        (Some(now_ms() + 1), true),
    ] {
        let report = later
            .dispose_effects(&by, &fiber, &ids, gone)
            .await
            .unwrap();
        assert_eq!(report.complete, complete, "{gone:?} {report:?}");
    }
    assert_eq!(*handles.lock().unwrap(), [None]);
}
