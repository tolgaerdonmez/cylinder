//! plugin-runtime: typed service registry and isolated scopes.

use std::sync::Arc;

use cylinder_core::{Error, PluginSpec, Runtime, ServiceKey};

trait Greeter: Send + Sync {
    fn greet(&self) -> String;
}

struct Hello(&'static str);

impl Greeter for Hello {
    fn greet(&self) -> String {
        self.0.to_owned()
    }
}

const GREETER: ServiceKey<dyn Greeter> = ServiceKey::new("greeter");
const WORKSPACE: ServiceKey<String> = ServiceKey::new("workspace");
const SHARED: ServiceKey<String> = ServiceKey::new("shared");

fn provider(name: &'static str, word: &'static str) -> PluginSpec {
    PluginSpec::new(name, move |ctx| async move {
        ctx.provide(&GREETER, Arc::new(Hello(word)) as Arc<dyn Greeter>)?;
        Ok(())
    })
    .provides("greeter")
}

#[tokio::test]
async fn provide_and_get() {
    let rt = Runtime::new();
    let a = rt.ctx().load(provider("a", "hi")).await;
    a.ready().unwrap();
    let got = rt.ctx().get(&GREETER).expect("provided");
    assert_eq!(got.greet(), "hi");
    // Same instance for every reader.
    assert!(Arc::ptr_eq(&got, &rt.ctx().get(&GREETER).unwrap()));
}

#[tokio::test]
async fn duplicate_provide_is_refused() {
    let rt = Runtime::new();
    rt.ctx().load(provider("a", "hi")).await.ready().unwrap();
    let b = rt.ctx().load(provider("b", "hey")).await;
    let err = b.ready().unwrap_err();
    assert!(matches!(err, Error::PluginFailed { .. }), "{err}");
    assert!(err.to_string().contains("greeter"), "{err}");
    assert_eq!(rt.ctx().get(&GREETER).unwrap().greet(), "hi");
}

#[tokio::test]
async fn provide_is_removed_on_unload() {
    let rt = Runtime::new();
    let a = rt.ctx().load(provider("a", "hi")).await;
    a.dispose().await;
    assert!(rt.ctx().get(&GREETER).is_none());
}

#[tokio::test]
async fn isolated_name_stays_local() {
    let rt = Runtime::new();
    let child = rt.ctx().isolate(&["workspace"]);
    let sibling = rt.ctx().isolate(&["workspace"]);
    child
        .load(PluginSpec::new("ws", |ctx| async move {
            ctx.provide(&WORKSPACE, Arc::new("grant-1".to_owned()))?;
            Ok(())
        }))
        .await
        .ready()
        .unwrap();
    assert_eq!(
        child.get(&WORKSPACE).as_deref().map(String::as_str),
        Some("grant-1")
    );
    assert!(rt.ctx().get(&WORKSPACE).is_none());
    assert!(sibling.get(&WORKSPACE).is_none());
    // The sibling can provide its own value under the same name.
    sibling
        .provide(&WORKSPACE, Arc::new("grant-2".to_owned()))
        .unwrap();
    assert_eq!(child.get(&WORKSPACE).unwrap().as_str(), "grant-1");
}

#[tokio::test]
async fn non_isolated_name_is_shared() {
    let rt = Runtime::new();
    let child = rt.ctx().isolate(&["workspace"]);
    child
        .load(PluginSpec::new("s", |ctx| async move {
            ctx.provide(&SHARED, Arc::new("everyone".to_owned()))?;
            Ok(())
        }))
        .await
        .ready()
        .unwrap();
    assert_eq!(rt.ctx().get(&SHARED).unwrap().as_str(), "everyone");
}

#[tokio::test]
async fn wrong_type_under_a_name_is_not_returned() {
    let rt = Runtime::new();
    rt.ctx()
        .provide(&SHARED, Arc::new("text".to_owned()))
        .unwrap();
    let as_number: ServiceKey<u32> = ServiceKey::new("shared");
    assert!(rt.ctx().get(&as_number).is_none());
}

#[tokio::test]
async fn provide_guard_refuses() {
    let rt = Runtime::new();
    rt.guard_provide(Arc::new(|req| {
        if req.name == "greeter" && req.plugin != "a" {
            Err("only `a` may provide it".to_owned())
        } else {
            Ok(())
        }
    }));
    let b = rt.ctx().load(provider("b", "hey")).await;
    let err = b.ready().unwrap_err().to_string();
    assert!(err.contains("only `a` may provide it"), "{err}");
    rt.ctx().load(provider("a", "hi")).await.ready().unwrap();
}
