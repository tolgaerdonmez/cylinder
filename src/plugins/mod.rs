//! Plugins in cylinder: the first-party (native) catalog, and third-party plugins - what they
//! may reach, how they are trusted, and the session that loads them.
//!
//! - [`native`]: the first-party plugins `cy` loads from configuration.
//! - [`names`]: the names that are cylinder's own.
//! - [`guards`]: the plugins that are asked about every new request.
//! - [`bridge`]: the cylinder events and services that cross the process boundary.
//! - [`providers`]: the `providers` registry, through which grants issue capabilities, and the
//!   host extension that registers protocol and script providers in it.
//! - [`trust`]: installation, the content-addressed store, pins, signatures and removal.
//! - [`cli`]: `cy plugin …` and the commands plugins add.

pub mod approvals;
pub mod archive;
pub mod cli;
pub mod guards;
pub mod index;
pub mod names;
pub mod native;
pub mod providers;
pub mod sources;
pub mod trust;

use std::sync::Arc;

use cylinder_core::shared_state::StateChanged;
use cylinder_core::{Event, Journal, Runtime, Service, SharedState, mode};
use cylinder_plugin_host::{Bridge, Host, HostError, HostOptions, Installed, LogFn};
use serde::{Deserialize, Serialize};

use providers::{ProviderExtension, Providers};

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

/// The cylinder bridge: `render/output`, whose listeners start before output and fail closed, and
/// `state/changed`.
#[must_use]
pub fn bridge() -> Bridge {
    Bridge::new()
        .event::<RenderOutput>()
        .event::<StateChanged>()
        .security(RenderOutput::NAME)
}

/// The events this version calls the listeners of installed plugins for.
const CALLED: [&str; 2] = [RenderOutput::NAME, StateChanged::NAME];

/// What `manifest` counts on and no command of this version ever calls: capability providers, and
/// listeners on any event but those in [`CALLED`]. A plugin guards requests with a `[guard]`; one
/// that listens to some event for it would only seem to.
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

/// Why output was withheld.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("output withheld: a `render/output` listener failed ({0}); nothing was printed")]
pub struct Withheld(pub String);

/// A runtime with the journal, the `state` and `providers` services and the installed plugins
/// loaded.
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
    /// Opens a session with the cylinder [`bridge`].
    ///
    /// # Errors
    ///
    /// The `state` table cannot be created.
    pub async fn open(
        journal: Arc<Journal>,
        plugins: Vec<Installed>,
        options: HostOptions,
        log: Option<LogFn>,
    ) -> Result<Self, String> {
        let runtime = Runtime::new();
        let ctx = runtime.ctx();
        let state = SharedState::open(journal.store().clone()).map_err(|e| e.to_string())?;
        let providers = Arc::new(Providers::default());
        ctx.provide(&SharedState::key(), Arc::new(state.clone()))
            .map_err(|e| e.to_string())?;
        ctx.provide(&Journal::key(), journal.clone())
            .map_err(|e| e.to_string())?;
        ctx.provide(&Providers::key(), providers.clone())
            .map_err(|e| e.to_string())?;
        let mut builder = Host::builder(bridge())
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
