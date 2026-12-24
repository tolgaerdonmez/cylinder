//! The plugin conformance suite.
//!
//! Every conformance sample - TypeScript, Python, the prebuilt Rust binary and the in-process
//! native twin - implements the same behaviour, named by a suffix `S` (`ts`, `py`, `rs`,
//! `native`): a `greeter-S` service, listeners on the `sample/*` events, a `hello-S` command,
//! a `sample-S` capability provider and compensators. [`scenarios`] checks that behaviour through
//! the runtime only, so the same checks run against a native plugin and its protocol twins.
//!
//! This is test support: its functions assert and panic on purpose.

#![allow(
    clippy::missing_panics_doc,
    reason = "test support: its functions assert and panic on purpose"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cylinder_core::shared_state::StateHandle;
use cylinder_core::{
    BoxError, Ctx, DynamicKind, Event, FiberHandle, Journal, On, PluginSpec, Roots, Runtime,
    Service, SharedState, Store, mode,
};
use cylinder_plugin_host::{Bridge, Caller, Host, HostOptions, Installed, JsonService, json_key};
use cylinder_plugin_sdk::rpc::RpcError;
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// `sample/decide`: waterfall over a string.
pub struct SampleDecide;
/// `sample/approve`: serial, first approval wins.
pub struct SampleApprove;
/// `sample/collect`: parallel.
pub struct SampleCollect;
/// `sample/notify`: emit.
pub struct SampleNotify;
/// `sample/ping`: serial, answered by the host's `pinger` plugin; plugins dispatch it.
pub struct SamplePing;
/// `sample/sync`: a synchronous bail event, host-only.
pub struct SampleSync;

/// Arguments of `sample/decide`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecideArgs {
    /// The value being decided.
    pub value: String,
}

/// Arguments of `sample/approve`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApproveArgs {
    /// Whose approval is asked.
    pub who: String,
}

/// Arguments of `sample/collect` and `sample/notify`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CountArgs {
    /// A number.
    pub n: i64,
}

/// Arguments of `sample/ping`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PingArgs {
    /// The dispatcher.
    pub from: String,
}

impl Event for SampleDecide {
    const NAME: &'static str = "sample/decide";
    type Args = DecideArgs;
    type Out = String;
    type Mode = mode::Waterfall;
}

impl Event for SampleApprove {
    const NAME: &'static str = "sample/approve";
    type Args = ApproveArgs;
    type Out = String;
    type Mode = mode::Serial;
}

impl Event for SampleCollect {
    const NAME: &'static str = "sample/collect";
    type Args = CountArgs;
    type Out = ();
    type Mode = mode::Parallel;
}

impl Event for SampleNotify {
    const NAME: &'static str = "sample/notify";
    type Args = CountArgs;
    type Out = ();
    type Mode = mode::Emit;
}

impl Event for SamplePing {
    const NAME: &'static str = "sample/ping";
    type Args = PingArgs;
    type Out = String;
    type Mode = mode::Serial;
}

impl Event for SampleSync {
    const NAME: &'static str = "sample/sync";
    type Args = CountArgs;
    type Out = String;
    type Mode = mode::Bail;
}

/// The suite's bridge: the `sample/*` events, `sample/decide` marked as a security event.
#[must_use]
pub fn bridge() -> Bridge {
    Bridge::new()
        .event::<SampleDecide>()
        .event::<SampleApprove>()
        .event::<SampleCollect>()
        .event::<SampleNotify>()
        .event::<SamplePing>()
        .local::<SampleSync>()
        .security(SampleDecide::NAME)
}

/// The repository root.
#[must_use]
pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The config every sample is installed with.
#[must_use]
pub fn sample_config() -> Value {
    json!({ "greeting": "hi" })
}

/// A protocol sample: `ts`, `py` or `rs` (the prebuilt binary at `rs_binary`).
///
/// # Panics
///
/// When the sample's manifest is missing or invalid.
#[must_use]
pub fn sample(suffix: &str, rs_binary: Option<&Path>, scratch: &Path) -> Installed {
    let dir = if suffix == "rs" {
        let dir = scratch.join("conformance-rs");
        std::fs::create_dir_all(&dir).unwrap();
        let ts = std::fs::read_to_string(
            repo().join("plugins/samples/conformance-ts/cylinder-plugin.toml"),
        )
        .unwrap()
        .replace("conformance-ts", "conformance-rs")
        .replace("greeter-ts", "greeter-rs")
        .replace("hello-ts", "hello-rs")
        .replace("sample-ts", "sample-rs")
        .replace("TypeScript", "Rust")
        .replace(
            r#"command = ["bun", "--no-install", "run", "plugin.ts"]"#,
            &format!(
                "command = [{:?}]",
                rs_binary.expect("rs binary").display().to_string()
            ),
        );
        std::fs::write(dir.join("cylinder-plugin.toml"), ts).unwrap();
        dir
    } else {
        repo().join(format!("plugins/samples/conformance-{suffix}"))
    };
    Installed::from_dir(&dir)
        .unwrap()
        .with_config(sample_config())
}

/// A runtime, a journal, the shared state service and a host, over a database in a temp dir.
pub struct Harness {
    /// The runtime.
    pub runtime: Runtime,
    /// The host.
    pub host: Host,
    /// The journal.
    pub journal: Arc<Journal>,
    /// The `state` service.
    pub state: SharedState,
    /// Fibers of the loaded plugins, in name order.
    pub fibers: Vec<FiberHandle>,
    /// The database file.
    pub db: PathBuf,
}

/// Fast timeouts for tests.
#[must_use]
pub fn test_options() -> HostOptions {
    HostOptions {
        start_timeout: Duration::from_secs(20),
        call_timeout: Duration::from_secs(20),
        shutdown_grace: Duration::from_secs(2),
        ..HostOptions::default()
    }
}

impl Harness {
    /// A harness over the database `db` with `plugins` installed and loaded, plus the native
    /// `pinger` (answers `sample/ping`) and, when `twin`, the native conformance twin.
    ///
    /// # Panics
    ///
    /// When the database cannot be opened.
    pub async fn new(db: &Path, plugins: Vec<Installed>, options: HostOptions, twin: bool) -> Self {
        let store = Arc::new(Store::open(db).unwrap());
        let roots = Roots::new().with("resources", db.parent().unwrap().join("resources"));
        let journal = Arc::new(Journal::new(store.clone(), roots));
        let state = SharedState::open(store).unwrap();
        let runtime = Runtime::new();
        let ctx = runtime.ctx();
        ctx.provide(&SharedState::key(), Arc::new(state.clone()))
            .unwrap();
        ctx.provide(&Journal::key(), journal.clone()).unwrap();
        let host = Host::builder(bridge())
            .journal(journal.clone())
            .options(options)
            .build();
        for p in plugins {
            host.install(p);
        }
        ctx.load(pinger()).await.ready().unwrap();
        if twin {
            ctx.load(native_twin(journal.clone()))
                .await
                .ready()
                .unwrap();
        }
        let fibers = host.load(&ctx).await;
        Self {
            runtime,
            host,
            journal,
            state,
            fibers,
            db: db.to_path_buf(),
        }
    }

    /// The root context.
    #[must_use]
    pub fn ctx(&self) -> Ctx {
        self.runtime.ctx()
    }

    /// Calls `service.method` as host code would.
    ///
    /// # Errors
    ///
    /// The service's error; a missing service is [`RpcError`] `UNAVAILABLE`.
    pub async fn call(
        &self,
        service: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let ctx = self.ctx();
        let svc = ctx.get(&json_key(service)).ok_or_else(|| {
            RpcError::new(
                cylinder_plugin_sdk::protocol::code::UNAVAILABLE,
                service.to_owned(),
            )
        })?;
        svc.call(
            &Caller {
                plugin: "host".to_owned(),
                ctx: Some(ctx.clone()),
            },
            method,
            params,
        )
        .await
    }

    /// The state service as host code sees it (it may read `shared/...`).
    #[must_use]
    pub fn reader(&self) -> StateHandle {
        self.state.as_plugin("host")
    }

    /// The value under a `shared/...` key.
    #[must_use]
    pub fn shared(&self, key: &str) -> Option<Value> {
        self.reader().get(key).unwrap().map(|e| e.value)
    }

    /// Waits up to five seconds for a `shared/...` key to appear.
    pub async fn eventually(&self, key: &str) -> Option<Value> {
        for _ in 0..100 {
            if let Some(v) = self.shared(key) {
                return Some(v);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        None
    }

    /// Shuts the host down and disposes the runtime.
    pub async fn close(self) {
        self.host.shutdown().await;
        self.runtime.dispose().await;
    }
}

/// The native plugin answering `sample/ping` with `pong:<from>`.
#[must_use]
pub fn pinger() -> PluginSpec {
    PluginSpec::new("pinger", |ctx: Ctx| async move {
        ctx.on_serial::<SamplePing, _, _>(On::default(), |a| async move {
            Ok(Some(format!("pong:{}", a.from)))
        });
        Ok(())
    })
}

struct NativeGreeter {
    ctx: Ctx,
}

impl JsonService for NativeGreeter {
    fn call(
        &self,
        _caller: &Caller,
        method: &str,
        params: Value,
    ) -> BoxFuture<'static, Result<Value, RpcError>> {
        let ctx = self.ctx.clone();
        let method = method.to_owned();
        Box::pin(async move {
            let state = || ctx.service::<SharedState>().map(|s| s.scoped(&ctx));
            let failed = |e: &dyn std::fmt::Display| {
                RpcError::new(cylinder_plugin_sdk::protocol::code::REFUSED, e.to_string())
            };
            match method.as_str() {
                "greet" => Ok(json!(format!(
                    "hi, {}",
                    params["name"].as_str().unwrap_or_default()
                ))),
                "remember" => {
                    let key = params["key"].as_str().unwrap_or_default();
                    let version = state()
                        .unwrap()
                        .put(key, params["value"].clone(), None)
                        .map_err(|e| failed(&e))?;
                    Ok(json!({ "version": version }))
                }
                "recall" => {
                    let key = params["key"].as_str().unwrap_or_default();
                    let entry = state().unwrap().get(key).map_err(|e| failed(&e))?;
                    Ok(serde_json::to_value(entry).unwrap_or(Value::Null))
                }
                "ping" => {
                    let out = ctx
                        .serial::<SamplePing>(PingArgs {
                            from: "conformance-native".to_owned(),
                        })
                        .await
                        .map_err(|e| failed(&e))?;
                    Ok(json!(out))
                }
                other => Err(RpcError::new(
                    cylinder_plugin_sdk::protocol::code::METHOD_NOT_FOUND,
                    other.to_owned(),
                )),
            }
        })
    }
}

/// The in-process twin of the samples, suffix `native`.
#[must_use]
pub fn native_twin(journal: Arc<Journal>) -> PluginSpec {
    PluginSpec::new("conformance-native", move |ctx: Ctx| {
        let journal = journal.clone();
        async move {
            const S: &str = "native";
            ctx.provide(
                &json_key("greeter-native"),
                Arc::new(NativeGreeter { ctx: ctx.clone() }),
            )?;
            ctx.on_waterfall::<SampleDecide, _, _>(On::default(), |a, next| async move {
                if a.value == "short" {
                    return Ok(format!("short:{S}"));
                }
                let inner = next(DecideArgs {
                    value: format!("{}+{S}", a.value),
                })
                .await?;
                Ok(format!("{inner}!{S}"))
            });
            ctx.on_serial::<SampleApprove, _, _>(On::default(), |a| async move {
                Ok((a.who == S).then(|| format!("approved-by-{S}")))
            });
            let c = ctx.clone();
            ctx.on_parallel::<SampleCollect, _, _>(On::default(), move |a| {
                let c = c.clone();
                async move {
                    let state = c.service::<SharedState>().ok_or("no state")?;
                    state
                        .scoped(&c)
                        .put(&format!("shared/collect/{S}"), json!(a.n), None)?;
                    Ok(())
                }
            });
            let c = ctx.clone();
            ctx.on_emit::<SampleNotify, _>(On::default(), move |a| {
                let state = c.service::<SharedState>().ok_or("no state")?;
                state
                    .scoped(&c)
                    .put(&format!("shared/notified/{S}"), json!(a.n), None)?;
                Ok(())
            });
            let c = ctx.clone();
            journal.compensator_dynamic(
                &ctx,
                DynamicKind {
                    kind: "conformance-native.cleanup".to_owned(),
                    version: 1,
                    validate: Arc::new(|_| Ok(())),
                },
                move |comp| {
                    let c = c.clone();
                    async move {
                        let item = comp.payload["item"].as_str().unwrap_or_default().to_owned();
                        let state = c.service::<SharedState>().ok_or("no state")?;
                        state.scoped(&c).put(
                            &format!("shared/cleaned/{S}/{item}"),
                            json!(true),
                            None,
                        )?;
                        Ok::<(), BoxError>(())
                    }
                },
            );
            Ok(())
        }
    })
}

/// The scenarios every sample passes, native twin included.
pub mod scenarios {
    use super::{
        ApproveArgs, CountArgs, DecideArgs, Harness, SampleApprove, SampleCollect, SampleDecide,
        SampleNotify,
    };
    use serde_json::json;

    /// `greeter-S.greet` uses the config's greeting.
    pub async fn greet(h: &Harness, s: &str) {
        let out = h
            .call(&format!("greeter-{s}"), "greet", json!({ "name": "ada" }))
            .await
            .unwrap();
        assert_eq!(out, json!("hi, ada"), "{s}");
    }

    /// The plugin writes and reads its own namespace and `shared/` through `state`, and is
    /// refused another plugin's namespace.
    pub async fn state(h: &Harness, s: &str) {
        let svc = format!("greeter-{s}");
        let own = format!("conformance-{s}/k");
        let v = h
            .call(&svc, "remember", json!({ "key": own, "value": 42 }))
            .await
            .unwrap();
        assert_eq!(v["version"], json!(1), "{s}");
        let got = h.call(&svc, "recall", json!({ "key": own })).await.unwrap();
        assert_eq!(got["value"], json!(42), "{s}");
        assert_eq!(got["writer"], json!(format!("conformance-{s}")), "{s}");
        let shared = format!("shared/k-{s}");
        h.call(&svc, "remember", json!({ "key": shared, "value": "x" }))
            .await
            .unwrap();
        assert_eq!(h.shared(&shared), Some(json!("x")), "{s}");
        let refused = h
            .call(&svc, "remember", json!({ "key": "pinger/k", "value": 1 }))
            .await
            .unwrap_err();
        assert!(refused.message.contains("outside"), "{s}: {refused}");
        assert!(h.reader().get("shared/x").unwrap().is_none());
    }

    /// The waterfall delegates through the plugin and short-circuits.
    pub async fn waterfall(h: &Harness, s: &str) {
        let ctx = h.ctx();
        let out = ctx
            .waterfall::<SampleDecide, _, _>(
                DecideArgs {
                    value: "x".to_owned(),
                },
                |a| async move { Ok(format!("inner({})", a.value)) },
            )
            .await
            .unwrap();
        assert_eq!(out, format!("inner(x+{s})!{s}"));
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = ran.clone();
        let out = ctx
            .waterfall::<SampleDecide, _, _>(
                DecideArgs {
                    value: "short".to_owned(),
                },
                move |_| async move {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok("inner".to_owned())
                },
            )
            .await
            .unwrap();
        assert_eq!(out, format!("short:{s}"));
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// Serial: the plugin's answer stops dispatch; `null` passes.
    pub async fn serial(h: &Harness, s: &str) {
        let ctx = h.ctx();
        let out = ctx
            .serial::<SampleApprove>(ApproveArgs { who: s.to_owned() })
            .await
            .unwrap();
        assert_eq!(out, Some(format!("approved-by-{s}")));
        let none = ctx
            .serial::<SampleApprove>(ApproveArgs {
                who: "nobody".to_owned(),
            })
            .await
            .unwrap();
        assert_eq!(none, None);
    }

    /// Parallel: dispatch waits for the plugin's work.
    pub async fn parallel(h: &Harness, s: &str) {
        h.ctx()
            .parallel::<SampleCollect>(CountArgs { n: 7 })
            .await
            .unwrap();
        assert_eq!(h.shared(&format!("shared/collect/{s}")), Some(json!(7)));
    }

    /// Emit: dispatch returns at once; the plugin still gets the notification.
    pub async fn emit(h: &Harness, s: &str) {
        h.ctx().emit::<SampleNotify>(&CountArgs { n: 9 });
        assert_eq!(
            h.eventually(&format!("shared/notified/{s}")).await,
            Some(json!(9))
        );
    }

    /// The plugin dispatches `sample/ping` and gets the host listener's answer.
    pub async fn dispatch(h: &Harness, s: &str) {
        let out = h
            .call(&format!("greeter-{s}"), "ping", json!({}))
            .await
            .unwrap();
        assert_eq!(out, json!(format!("pong:conformance-{s}")));
    }

    /// Every scenario above, in order.
    pub async fn all(h: &Harness, s: &str) {
        greet(h, s).await;
        state(h, s).await;
        waterfall(h, s).await;
        serial(h, s).await;
        parallel(h, s).await;
        emit(h, s).await;
        dispatch(h, s).await;
    }
}

/// Writes a Python test plugin `name` under `root` with the SDK copied in: the manifest gets
/// `name`, `version`, `command` and then `manifest`; `plugin.py` runs `body` between creating
/// `plugin = Plugin()` and `plugin.serve()`.
///
/// # Panics
///
/// When the files cannot be written.
#[must_use]
pub fn python_fixture(root: &Path, name: &str, manifest: &str, body: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["cylinder_plugin.py", "cylinder_plugin_protocol.py"] {
        std::fs::copy(repo().join("sdk/python").join(file), dir.join(file)).unwrap();
    }
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        format!(
            "name = \"{name}\"\nversion = \"1.0.0\"\ncommand = [\"python3\", \"-I\", \"-B\", \
             \"-u\", \"plugin.py\"]\n{manifest}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("plugin.py"),
        format!(
            "import os, sys, threading\nsys.path.insert(0, \
             os.path.dirname(os.path.abspath(__file__)))\nfrom cylinder_plugin import Plugin, \
             RpcError\nplugin = Plugin()\n{body}\nplugin.serve()\n"
        ),
    )
    .unwrap();
    dir
}

/// Copies a directory tree (plain files and directories only).
///
/// # Panics
///
/// When a file cannot be copied.
pub fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}
