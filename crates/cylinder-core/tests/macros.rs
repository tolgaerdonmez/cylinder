//! service-macros: the explicit optional marker and `service!`.

use std::sync::Arc;

use cylinder_core::{Inject, PluginSpec, Requirement, Runtime, Service};

trait Greeter: Send + Sync {
    fn greet(&self) -> String;
}

trait Notifier: Send + Sync {}

cylinder_core::service!(pub dyn Greeter => "greeter", GreeterExt::greeter);
cylinder_core::service!(dyn Notifier => "notifier", NotifierExt::notifier);

struct Hello;

impl Greeter for Hello {
    fn greet(&self) -> String {
        "hello".to_owned()
    }
}

#[derive(Inject)]
struct Deps {
    greeter: Arc<dyn Greeter>,
    #[inject(optional)]
    notifier: Option<Arc<dyn Notifier>>,
}

#[test]
fn optional_marker_makes_the_requirement_optional() {
    assert_eq!(
        Deps::requirements(),
        vec![
            Requirement {
                name: "greeter",
                optional: false
            },
            Requirement {
                name: "notifier",
                optional: true
            },
        ]
    );
}

#[tokio::test]
async fn optional_marker_starts_without_the_service() {
    let rt = Runtime::new();
    rt.ctx()
        .load(
            PluginSpec::new("hello", |ctx| async move {
                ctx.provide(&<dyn Greeter>::key(), Arc::new(Hello) as Arc<dyn Greeter>)?;
                Ok(())
            })
            .provides("greeter"),
        )
        .await
        .ready()
        .unwrap();
    let deps = Deps::resolve(&rt.ctx()).expect("greeter is enough");
    assert_eq!(deps.greeter.greet(), "hello");
    assert!(deps.notifier.is_none());
}

#[tokio::test]
async fn generated_accessor_returns_the_service() {
    let rt = Runtime::new();
    assert!(rt.ctx().greeter().is_none());
    assert_eq!(<dyn Greeter as Service>::NAME, "greeter");
    rt.ctx()
        .load(PluginSpec::new("hello", |ctx| async move {
            ctx.provide(&<dyn Greeter>::key(), Arc::new(Hello) as Arc<dyn Greeter>)?;
            Ok(())
        }))
        .await
        .ready()
        .unwrap();
    assert_eq!(rt.ctx().greeter().unwrap().greet(), "hello");
    assert!(NotifierExt::notifier(&rt.ctx()).is_none());
}
