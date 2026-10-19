//! plugin-runtime: plugin lifecycle, dependency waiting and `#[derive(Inject)]`.

use std::sync::{Arc, Mutex};

use cylinder_core::{
    Ctx, Error, FiberState, Inject, Plugin, PluginSpec, Runtime, Service, ServiceKey,
};

trait Store: Send + Sync {
    fn name(&self) -> &'static str;
}

impl Service for dyn Store {
    const NAME: &'static str = "store";
}

trait Notifier: Send + Sync {}

impl Service for dyn Notifier {
    const NAME: &'static str = "notifier";
}

struct Mem;
impl Store for Mem {
    fn name(&self) -> &'static str {
        "mem"
    }
}

const BACKUP: ServiceKey<dyn Store> = ServiceKey::new("backup-store");

fn store_provider() -> PluginSpec {
    PluginSpec::new("store-mem", |ctx| async move {
        ctx.provide(&<dyn Store>::key(), Arc::new(Mem) as Arc<dyn Store>)?;
        Ok(())
    })
    .provides("store")
}

#[derive(Inject)]
struct Deps {
    store: Arc<dyn Store>,
    notifier: Option<Arc<dyn Notifier>>,
}

type Log = Arc<Mutex<Vec<String>>>;

/// Per-test logs, keyed by the consumer's config (typed configs must be plain data).
static LOGS: Mutex<Vec<(String, Log)>> = Mutex::new(Vec::new());

fn log_for(key: &str) -> Log {
    let mut logs = LOGS.lock().unwrap();
    if let Some((_, log)) = logs.iter().find(|(k, _)| k == key) {
        return log.clone();
    }
    let log = Log::default();
    logs.push((key.to_owned(), log.clone()));
    log
}

struct Consumer;

impl Plugin for Consumer {
    const NAME: &'static str = "consumer";
    type Config = String;
    type Deps = Deps;

    fn apply(
        ctx: Ctx,
        key: String,
        deps: Deps,
    ) -> impl Future<Output = Result<(), cylinder_core::BoxError>> + Send {
        let log = log_for(&key);
        log.lock().unwrap().push(format!(
            "apply store={} notifier={}",
            deps.store.name(),
            deps.notifier.is_some()
        ));
        let log2 = log.clone();
        ctx.add_disposer(
            "log",
            cylinder_core::Disposer::sync(move || {
                log2.lock().unwrap().push("dispose".to_owned());
                Ok(())
            }),
        );
        std::future::ready(Ok(()))
    }
}

#[tokio::test]
async fn pending_until_the_dependency_appears() {
    let rt = Runtime::new();
    let log = log_for("pending");
    let b = rt.ctx().plugin::<Consumer>("pending".into()).await;
    assert_eq!(b.state(), FiberState::Pending);
    rt.ctx().load(store_provider()).await;
    assert_eq!(b.state(), FiberState::Active);
    assert_eq!(*log.lock().unwrap(), ["apply store=mem notifier=false"]);
}

#[tokio::test]
async fn unload_and_wait_again() {
    let rt = Runtime::new();
    let log = log_for("unload");
    let a = rt.ctx().load(store_provider()).await;
    let b = rt.ctx().plugin::<Consumer>("unload".into()).await;
    assert_eq!(b.state(), FiberState::Active);
    a.dispose().await;
    assert_eq!(b.state(), FiberState::Pending);
    assert_eq!(log.lock().unwrap().last().unwrap(), "dispose");
    rt.ctx().load(store_provider()).await;
    assert_eq!(b.state(), FiberState::Active);
    assert_eq!(log.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn missing_service_is_named() {
    let rt = Runtime::new();
    rt.declare_provider("store-sqlite", &["store"]);
    let b = rt.ctx().plugin::<Consumer>("missing".into()).await;
    let err = b.ready().unwrap_err();
    let Error::Pending { plugin, missing } = &err else {
        panic!("expected pending, got {err}");
    };
    assert_eq!(plugin, "consumer");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].name, "store");
    assert_eq!(missing[0].candidates, ["store-sqlite"]);
    let text = err.to_string();
    assert!(
        text.contains("`store`") && text.contains("store-sqlite"),
        "{text}"
    );
    let diag = rt.diagnostics();
    assert_eq!(diag.fiber("consumer").unwrap().waiting_for, ["store"]);
}

#[tokio::test]
async fn cycle_is_reported() {
    let rt = Runtime::new();
    let x = PluginSpec::new("x", |_| async { Ok(()) })
        .requires("y")
        .provides("x");
    let y = PluginSpec::new("y", |_| async { Ok(()) })
        .requires("x")
        .provides("y");
    rt.ctx().load(x).await;
    rt.ctx().load(y).await;
    let cycles = rt.diagnostics().cycles;
    assert_eq!(cycles.len(), 1, "{cycles:?}");
    let c = &cycles[0];
    assert!(
        *c == ["y", "x", "y"] || *c == ["x", "y", "x"],
        "unexpected cycle {c:?}"
    );
}

#[tokio::test]
async fn failed_start_tears_down_its_effects() {
    let rt = Runtime::new();
    let log = Log::default();
    let log2 = log.clone();
    let spec = PluginSpec::new("broken", move |ctx| {
        let log = log2.clone();
        async move {
            let l = log.clone();
            ctx.add_disposer(
                "first",
                cylinder_core::Disposer::sync(move || {
                    l.lock().unwrap().push("first undone".to_owned());
                    Ok(())
                }),
            );
            Err("boom".into())
        }
    });
    let h = rt.ctx().load(spec).await;
    assert_eq!(h.state(), FiberState::Failed);
    assert_eq!(*log.lock().unwrap(), ["first undone"]);
    let err = h.ready().unwrap_err().to_string();
    assert!(err.contains("boom"), "{err}");
}

#[tokio::test]
async fn panicking_start_fails_the_plugin() {
    let rt = Runtime::new();
    let h = rt
        .ctx()
        .load(PluginSpec::new("panics", |_| async { panic!("kaboom") }))
        .await;
    assert_eq!(h.state(), FiberState::Failed);
    assert!(h.ready().unwrap_err().to_string().contains("kaboom"));
}

#[derive(Inject)]
struct Keyed {
    #[inject(key = BACKUP)]
    backup: Arc<dyn Store>,
}

#[test]
fn derive_lists_requirements() {
    let reqs = <Deps as Inject>::requirements();
    assert_eq!(reqs.len(), 2);
    assert_eq!((reqs[0].name, reqs[0].optional), ("store", false));
    assert_eq!((reqs[1].name, reqs[1].optional), ("notifier", true));
    let keyed = <Keyed as Inject>::requirements();
    assert_eq!((keyed[0].name, keyed[0].optional), ("backup-store", false));
}

#[tokio::test]
async fn derive_resolves_keyed_fields() {
    let rt = Runtime::new();
    let ctx = rt.ctx();
    assert!(Keyed::resolve(&ctx).is_none());
    ctx.provide(&BACKUP, Arc::new(Mem) as Arc<dyn Store>)
        .unwrap();
    assert_eq!(Keyed::resolve(&ctx).unwrap().backup.name(), "mem");
}

#[tokio::test]
async fn child_plugins_are_disposed_with_their_parent() {
    let rt = Runtime::new();
    let parent = rt
        .ctx()
        .load(PluginSpec::new("parent", |ctx| async move {
            ctx.load(store_provider()).await;
            Ok(())
        }))
        .await;
    assert!(rt.ctx().has("store"));
    parent.dispose().await;
    assert!(!rt.ctx().has("store"));
    assert_eq!(
        rt.diagnostics().fiber("store-mem").unwrap().state,
        FiberState::Disposed
    );
}
