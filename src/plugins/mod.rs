//! Plugins in cylinder: the first-party (native) catalog, and third-party plugins - what they
//! may reach, how they are trusted, and the session that loads them.
//!
//! - [`native`]: the first-party plugins `cy` loads from configuration.
//! - [`bridge`]: the cylinder events and services that cross the process boundary.
//! - [`providers`]: the `providers` registry, through which grants issue capabilities, and the
//!   host extension that registers protocol and script providers in it.
//! - [`trust`]: installation, the content-addressed store, pins, signatures and removal.
//! - [`cli`]: `cy plugin …` and the commands plugins add.

pub mod approvals;
pub mod archive;
pub mod cli;
pub mod index;
pub mod native;
pub mod providers;
pub mod sources;
pub mod trust;

use std::sync::Arc;

use cylinder_core::shared_state::StateChanged;
use cylinder_core::{Event, Journal, Runtime, Service, SharedState, mode};
use cylinder_plugin_host::{Bridge, Host, HostError, HostOptions, Installed, LogFn};
use serde::{Deserialize, Serialize};

use crate::kernel::{Kernel, PolicyDecide};
use providers::{ProviderExtension, Providers};

/// Events whose listeners start eagerly for every command that fires them and fail closed.
pub const SECURITY_EVENTS: [&str; 5] = [
    "policy/decide",
    "grant/approve",
    "render/output",
    "cy/command",
    "lease/minted",
];

/// Which output stream text goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}

/// What `render/output` listeners receive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    /// The stream.
    pub stream: Stream,
    /// The text about to be written.
    pub text: String,
}

/// Around every piece of output a plugin command produces: listeners may rewrite (redact) it.
pub struct RenderOutput;

impl Event for RenderOutput {
    const NAME: &'static str = "render/output";
    type Args = Output;
    type Out = String;
    type Mode = mode::Waterfall;
}

/// The cylinder bridge: `policy/decide`, `render/output` and `state/changed`; every security
/// event marked.
#[must_use]
pub fn bridge() -> Bridge {
    let mut bridge = Bridge::new()
        .event::<PolicyDecide>()
        .event::<RenderOutput>()
        .event::<StateChanged>();
    for event in SECURITY_EVENTS {
        bridge = bridge.security(event);
    }
    bridge
}

/// The events this version calls the listeners of installed plugins for.
const CALLED: [&str; 2] = [RenderOutput::NAME, StateChanged::NAME];

/// What `manifest` counts on and no command of this version ever calls: capability providers, and
/// listeners on any event but those in [`CALLED`]. Grants are decided and issued without installed
/// plugins, so one that says `policy/decide` would only seem to guard them.
#[must_use]
pub fn never_called(manifest: &cylinder_plugin_sdk::manifest::Manifest) -> Vec<String> {
    let providers = manifest.providers.keys().map(|p| format!("provider `{p}`"));
    let listeners = manifest
        .listen
        .iter()
        .filter(|l| !CALLED.contains(&l.event.as_str()))
        .map(|l| format!("listener on `{}`", l.event));
    providers.chain(listeners).collect()
}

/// The owner config without the pinned (protocol and script) plugins' entries, for loading the
/// native plugin catalog from the same file.
///
/// # Errors
///
/// The owner config is not valid TOML.
pub fn native_config(
    config: &trust::OwnerConfig,
) -> Result<cylinder_core::ConfigSet, cylinder_core::ConfigError> {
    let mut table: toml::Table =
        toml::from_str(&config.text()).map_err(|e| cylinder_core::ConfigError {
            file: Some(config.path().display().to_string()),
            line: None,
            path: String::new(),
            message: e.to_string(),
        })?;
    if let Some(toml::Value::Table(plugins)) = table.get_mut("plugins") {
        plugins.retain(|_, entry| entry.get("hash").is_none());
    }
    let text = toml::to_string(&table).unwrap_or_default();
    cylinder_core::ConfigSet::from_sources(&[(config.path().display().to_string(), text)])
}

/// Why output was withheld.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("output withheld: a `render/output` listener failed ({0}); nothing was printed")]
pub struct Withheld(pub String);

/// A runtime with the journal, the `state` and `providers` services, the kernel's guard and the
/// installed plugins loaded.
pub struct Session {
    /// The runtime.
    pub runtime: Runtime,
    /// The journal.
    pub journal: Arc<Journal>,
    /// The `state` service.
    pub state: SharedState,
    /// The `providers` service.
    pub providers: Arc<Providers>,
    /// The plugin host.
    pub host: Host,
}

impl Session {
    /// Opens a session with the cylinder [`bridge`]. The kernel's provide guard is installed
    /// before any plugin loads.
    ///
    /// # Errors
    ///
    /// The `state` table cannot be created.
    pub async fn open(
        journal: Arc<Journal>,
        kernel: &Kernel,
        plugins: Vec<Installed>,
        options: HostOptions,
        log: Option<LogFn>,
    ) -> Result<Self, String> {
        Self::open_with(
            bridge(),
            journal,
            kernel,
            plugins,
            options,
            log,
            |_| async {},
        )
        .await
    }

    /// Opens a session with `bridge`, running `before` on the root context after the core
    /// services are provided and before the installed plugins load (native plugins load there).
    ///
    /// # Errors
    ///
    /// The `state` table cannot be created.
    pub async fn open_with<F, Fut>(
        bridge: Bridge,
        journal: Arc<Journal>,
        kernel: &Kernel,
        plugins: Vec<Installed>,
        options: HostOptions,
        log: Option<LogFn>,
        before: F,
    ) -> Result<Self, String>
    where
        F: FnOnce(cylinder_core::Ctx) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let runtime = Runtime::new();
        kernel.install(&runtime, Vec::new());
        let ctx = runtime.ctx();
        let state = SharedState::open(journal.store().clone()).map_err(|e| e.to_string())?;
        let providers = Arc::new(Providers::default());
        ctx.provide(&SharedState::key(), Arc::new(state.clone()))
            .map_err(|e| e.to_string())?;
        ctx.provide(&Journal::key(), journal.clone())
            .map_err(|e| e.to_string())?;
        ctx.provide(&Providers::key(), providers.clone())
            .map_err(|e| e.to_string())?;
        before(ctx.clone()).await;
        let mut builder = Host::builder(bridge)
            .journal(journal.clone())
            .options(options)
            .extension(Arc::new(ProviderExtension::new(journal.clone())));
        if let Some(log) = log {
            builder = builder.log(log);
        }
        let host = builder.build();
        for plugin in plugins {
            host.install(plugin);
        }
        host.load(&ctx).await;
        Ok(Self {
            runtime,
            journal,
            state,
            providers,
            host,
        })
    }

    /// Passes `text` through `render/output`, starting its listeners first.
    ///
    /// # Errors
    ///
    /// [`Withheld`] when a listener cannot start, fails or times out: nothing may be printed.
    pub async fn render(&self, stream: Stream, text: String) -> Result<String, Withheld> {
        self.host
            .prepare(&[RenderOutput::NAME])
            .await
            .map_err(|e: HostError| Withheld(e.to_string()))?;
        self.runtime
            .ctx()
            .waterfall::<RenderOutput, _, _>(Output { stream, text }, |o| async move { Ok(o.text) })
            .await
            .map_err(|e| Withheld(e.to_string()))
    }

    /// Shuts plugin processes down and disposes the runtime (durable effects stay journaled).
    pub async fn close(self) {
        self.host.shutdown().await;
        self.runtime.dispose().await;
    }
}
