//! The shared `state` service: namespaces, versions, transactions and `state/changed`.

use std::sync::{Arc, Mutex};

use cylinder_core::shared_state::{Op, StateChange, StateChanged, StateError};
use cylinder_core::{Ctx, On, PluginSpec, Runtime, Service, SharedState, Store};
use serde_json::json;

fn state() -> SharedState {
    SharedState::open(Arc::new(Store::in_memory().unwrap())).unwrap()
}

#[test]
fn namespaces_are_enforced() {
    let s = state();
    let a = s.as_plugin("a");
    a.put("a/k", json!(1), None).unwrap();
    a.put("shared/k", json!(2), None).unwrap();
    for key in ["b/k", "a/", "shared/", "ab/k", "k", ""] {
        let err = a.put(key, json!(3), None).unwrap_err();
        assert!(
            matches!(err, StateError::Namespace { .. } | StateError::Key(_)),
            "{key}: {err}"
        );
    }
    assert!(s.as_plugin("b").get("b/k").unwrap().is_none());
    assert!(s.as_plugin("b").get("a/k").is_err());
    assert_eq!(
        s.as_plugin("b").get("shared/k").unwrap().unwrap().value,
        json!(2)
    );
}

#[test]
fn versions_and_expectations() {
    let s = state().as_plugin("p");
    assert_eq!(s.put("p/k", json!("a"), Some(0)).unwrap(), 1);
    assert_eq!(s.put("p/k", json!("b"), Some(1)).unwrap(), 2);
    let err = s.put("p/k", json!("c"), Some(1)).unwrap_err();
    assert!(
        matches!(
            err,
            StateError::Conflict {
                expected: 1,
                found: 2,
                ..
            }
        ),
        "{err}"
    );
    let entry = s.get("p/k").unwrap().unwrap();
    assert_eq!(
        (entry.value, entry.version, entry.writer.as_str()),
        (json!("b"), 2, "p")
    );
    assert!(s.delete("p/k", Some(2)).unwrap());
    assert!(s.get("p/k").unwrap().is_none());
    s.put("p/list/1", json!(1), None).unwrap();
    s.put("p/list/2", json!(2), None).unwrap();
    s.put("p/other", json!(3), None).unwrap();
    let keys: Vec<String> = s
        .list("p/list/")
        .unwrap()
        .into_iter()
        .map(|e| e.key)
        .collect();
    assert_eq!(keys, vec!["p/list/1", "p/list/2"]);
}

#[test]
fn a_transaction_is_all_or_nothing() {
    let s = state().as_plugin("p");
    s.put("p/b", json!(1), None).unwrap();
    let err = s
        .transaction(&[
            Op::Put {
                key: "p/a".into(),
                value: json!(1),
                expect: None,
            },
            Op::Put {
                key: "p/b".into(),
                value: json!(2),
                expect: Some(7),
            },
        ])
        .unwrap_err();
    assert!(matches!(err, StateError::Conflict { .. }), "{err}");
    assert!(s.get("p/a").unwrap().is_none());
    assert_eq!(s.get("p/b").unwrap().unwrap().value, json!(1));
    let versions = s
        .transaction(&[
            Op::Put {
                key: "p/a".into(),
                value: json!(1),
                expect: Some(0),
            },
            Op::Delete {
                key: "p/b".into(),
                expect: Some(1),
            },
        ])
        .unwrap();
    assert_eq!(versions, vec![Some(1), None]);
}

#[tokio::test]
async fn writes_emit_state_changed_and_are_shared() {
    let runtime = Runtime::new();
    let root = runtime.ctx();
    let s = state();
    root.provide(&SharedState::key(), Arc::new(s.clone()))
        .unwrap();
    let seen: Arc<Mutex<Vec<StateChange>>> = Arc::default();
    let sink = seen.clone();
    root.on_emit::<StateChanged, _>(On::default(), move |c| {
        sink.lock().unwrap().push(c.clone());
        Ok(())
    });
    let writer = PluginSpec::new("writer", |ctx: Ctx| async move {
        let state = ctx.service::<SharedState>().unwrap();
        state.scoped(&ctx).put("shared/k", json!("v"), None)?;
        Ok(())
    });
    root.load(writer).await.ready().unwrap();
    let reader = s.as_plugin("reader").get("shared/k").unwrap().unwrap();
    assert_eq!(
        (reader.value, reader.writer.as_str()),
        (json!("v"), "writer")
    );
    assert_eq!(
        *seen.lock().unwrap(),
        vec![StateChange {
            key: "shared/k".into(),
            writer: "writer".into(),
            version: Some(1)
        }]
    );
}
