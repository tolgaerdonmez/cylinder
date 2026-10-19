//! runtime-scopes: owned child scopes and intercept.

use std::sync::{Arc, Mutex};

use cylinder_core::{
    BoxError, Catalog, ConfigSet, Ctx, Disposer, FiberState, Plugin, PluginSpec, Runtime,
    ServiceKey,
};
use schemars::JsonSchema;
use serde::Deserialize;

const WORKSPACE: ServiceKey<String> = ServiceKey::new("workspace");
const SHARED: ServiceKey<String> = ServiceKey::new("shared");

fn workspace(
    plugin: &'static str,
    value: &'static str,
    log: Arc<Mutex<Vec<String>>>,
) -> PluginSpec {
    PluginSpec::new(plugin, move |ctx| {
        let log = log.clone();
        async move {
            ctx.provide(&WORKSPACE, Arc::new(value.to_owned()))?;
            ctx.add_disposer(
                "log",
                Disposer::new(move || async move {
                    log.lock().unwrap().push(format!("{value} down"));
                    Ok(())
                }),
            );
            Ok(())
        }
    })
    .provides("workspace")
}

#[tokio::test]
async fn disposing_a_scope_tears_down_what_it_owns() {
    let rt = Runtime::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    rt.ctx()
        .provide(&SHARED, Arc::new("outside".to_owned()))
        .unwrap();
    let scope = rt.ctx().scope("grant g1", &["workspace"]);
    let plugin = scope.ctx().load(workspace("ws", "g1", log.clone())).await;
    plugin.ready().unwrap();
    assert_eq!(*scope.ctx().get(&WORKSPACE).unwrap(), "g1");
    assert!(rt.ctx().get(&WORKSPACE).is_none(), "isolated in the scope");
    assert_eq!(*scope.ctx().get(&SHARED).unwrap(), "outside");

    scope.dispose().await;
    assert_eq!(scope.state(), FiberState::Disposed);
    assert_eq!(plugin.state(), FiberState::Disposed);
    assert!(scope.ctx().get(&WORKSPACE).is_none());
    assert_eq!(*log.lock().unwrap(), ["g1 down"]);
    assert_eq!(*rt.ctx().get(&SHARED).unwrap(), "outside", "untouched");
}

#[tokio::test]
async fn sibling_scopes_are_isolated() {
    let rt = Runtime::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let a = rt.ctx().scope("project a", &["workspace"]);
    let b = rt.ctx().scope("project b", &["workspace"]);
    a.ctx()
        .load(workspace("ws", "a", log.clone()))
        .await
        .ready()
        .unwrap();
    b.ctx()
        .load(workspace("ws", "b", log.clone()))
        .await
        .ready()
        .unwrap();
    assert_eq!(*a.ctx().get(&WORKSPACE).unwrap(), "a");
    assert_eq!(*b.ctx().get(&WORKSPACE).unwrap(), "b");
    assert!(rt.ctx().get(&WORKSPACE).is_none());
    assert_eq!(a.ctx().scope_path(), "root > project a");
}

#[tokio::test]
async fn nested_scopes_dispose_with_their_parent() {
    let rt = Runtime::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let project = rt.ctx().scope("project p", &[]);
    let grant = project.ctx().scope("grant g", &["workspace"]);
    grant
        .ctx()
        .load(workspace("ws", "g", log.clone()))
        .await
        .ready()
        .unwrap();
    assert_eq!(grant.ctx().scope_path(), "root > project p > grant g");
    rt.dispose().await;
    assert_eq!(project.state(), FiberState::Disposed);
    assert_eq!(grant.state(), FiberState::Disposed);
    assert_eq!(*log.lock().unwrap(), ["g down"]);
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GreetConfig {
    greeting: String,
    #[serde(default)]
    tag: String,
}

static GREETINGS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

struct Greet;
impl Plugin for Greet {
    const NAME: &'static str = "greet";
    type Config = GreetConfig;
    type Deps = ();
    fn apply(
        _ctx: Ctx,
        config: GreetConfig,
        (): (),
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        GREETINGS
            .lock()
            .unwrap()
            .push((config.tag, config.greeting));
        std::future::ready(Ok(()))
    }
}

fn greetings(tag: &str) -> Vec<String> {
    GREETINGS
        .lock()
        .unwrap()
        .iter()
        .filter(|(t, _)| t == tag)
        .map(|(_, g)| g.clone())
        .collect()
}

fn table(text: &str) -> toml::Table {
    toml::from_str(text).unwrap()
}

#[tokio::test]
async fn intercept_overrides_config_in_its_scope() {
    let mut catalog = Catalog::new();
    catalog.register::<Greet>();
    let set = ConfigSet::from_sources(&[(
        "owner.toml",
        "[plugins.greet.config]\ngreeting = \"hi\"\ntag = \"intercept\"\n",
    )])
    .unwrap();
    let rt = Runtime::new();
    let inner = rt
        .ctx()
        .intercept("greet", table("greeting = \"hey\""))
        .intercept("other", table("x = 1"));
    assert_eq!(
        inner.intercepted("greet").unwrap()["greeting"].as_str(),
        Some("hey")
    );
    assert!(rt.ctx().intercepted("greet").is_none());

    catalog.load(&inner, &set).await.unwrap()[0]
        .ready()
        .unwrap();
    catalog.load(&rt.ctx(), &set).await.unwrap()[0]
        .ready()
        .unwrap();
    assert_eq!(greetings("intercept"), ["hey", "hi"]);
}

#[tokio::test]
async fn innermost_intercept_wins() {
    let rt = Runtime::new();
    let ctx = rt
        .ctx()
        .intercept("greet", table("greeting = \"outer\"\ntag = \"t\""))
        .intercept("greet", table("greeting = \"inner\""));
    let merged = ctx.intercepted("greet").unwrap();
    assert_eq!(merged["greeting"].as_str(), Some("inner"));
    assert_eq!(merged["tag"].as_str(), Some("t"));
}

#[tokio::test]
async fn invalid_intercept_names_the_intercept() {
    let mut catalog = Catalog::new();
    catalog.register::<Greet>();
    let set =
        ConfigSet::from_sources(&[("owner.toml", "[plugins.greet.config]\ngreeting = \"hi\"\n")])
            .unwrap();
    let rt = Runtime::new();
    let ctx = rt.ctx().intercept("greet", table("greeting = 7"));
    let err = catalog.load(&ctx, &set).await.unwrap_err();
    assert_eq!(err.file.as_deref(), Some("intercept greet"), "{err}");
    assert_eq!(err.path, "plugins.greet.config.greeting");
}
