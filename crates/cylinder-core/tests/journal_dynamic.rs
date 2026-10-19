//! Durable-effect kinds known only by name (protocol plugins' kinds).

use std::sync::{Arc, Mutex};

use cylinder_core::{Cause, DynamicKind, Journal, Roots, Runtime, Store};
use serde_json::{Value, json};

type Seen = Vec<(Value, Option<Value>)>;

fn kind(version: u32) -> DynamicKind {
    DynamicKind {
        kind: "plugin.revoke".to_owned(),
        version,
        validate: Arc::new(|v: &Value| {
            if v.get("token").is_some_and(Value::is_string) {
                Ok(())
            } else {
                Err("needs `token`".to_owned())
            }
        }),
    }
}

#[tokio::test]
async fn dynamic_kinds_journal_and_compensate() {
    let store = Arc::new(Store::in_memory().unwrap());
    let journal = Arc::new(Journal::new(store, Roots::new()));
    let runtime = Runtime::new();
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let sink = seen.clone();
    journal.compensator_dynamic(&runtime.ctx(), kind(2), move |c| {
        let sink = sink.clone();
        async move {
            sink.lock().unwrap().push((c.payload, c.handle));
            Ok(())
        }
    });
    let cause = Cause::new("plugin");
    let fiber = journal
        .open_fiber(&cause, "grant", &json!({}), None)
        .unwrap();

    // The payload check and the path check run before anything is written.
    assert!(
        journal
            .intent_dynamic(&cause, &fiber, &kind(2), "x", &json!({}))
            .is_err()
    );
    assert!(
        journal
            .intent_dynamic(
                &cause,
                &fiber,
                &kind(2),
                "x",
                &json!({ "token": "/etc/passwd" })
            )
            .is_err()
    );

    let intent = journal
        .intent_dynamic(&cause, &fiber, &kind(2), "lease", &json!({ "token": "t1" }))
        .unwrap();
    journal
        .commit_dynamic(&cause, intent, "plugin.revoke", &json!({ "ref": "r1" }))
        .unwrap();
    assert_eq!(
        journal.live_by_kind().unwrap().get("plugin.revoke"),
        Some(&1)
    );

    let report = journal.dispose_fiber(&cause, &fiber).await.unwrap();
    assert!(report.complete, "{report:?}");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![(json!({ "token": "t1" }), Some(json!({ "ref": "r1" })))]
    );
    assert_eq!(journal.live_by_kind().unwrap().len(), 0);
}

#[tokio::test]
async fn a_row_of_another_version_is_refused() {
    let store = Arc::new(Store::in_memory().unwrap());
    let journal = Arc::new(Journal::new(store, Roots::new()));
    let runtime = Runtime::new();
    let cause = Cause::new("plugin");
    let fiber = journal
        .open_fiber(&cause, "grant", &json!({}), None)
        .unwrap();
    let intent = journal
        .intent_dynamic(&cause, &fiber, &kind(1), "lease", &json!({ "token": "t1" }))
        .unwrap();
    journal
        .commit_dynamic(&cause, intent, "plugin.revoke", &json!({}))
        .unwrap();
    // The plugin was upgraded to payload version 2 without an upgrade path.
    let ran = Arc::new(Mutex::new(false));
    let flag = ran.clone();
    journal.compensator_dynamic(&runtime.ctx(), kind(2), move |_| {
        let flag = flag.clone();
        async move {
            *flag.lock().unwrap() = true;
            Ok(())
        }
    });
    let report = journal.dispose_fiber(&cause, &fiber).await.unwrap();
    assert_eq!(report.refused, 1, "{report:?}");
    assert!(
        !*ran.lock().unwrap(),
        "a refused row never reaches the compensator"
    );
    let refused = journal.report().unwrap().refused;
    assert_eq!(refused.len(), 1);
    assert!(
        refused[0].detail.as_deref().unwrap().contains("version 1"),
        "{refused:?}"
    );
}
