//! The plugin host for one command: a `cylinder-core` runtime with the kernel's guard, the host
//! services (journal, root store, clock, box name) and the first-party plugins in the default set
//! (`policy-layers`, `workspace-fs`, `github-app`), each of which the owner config can disable.

use std::sync::Arc;

use cylinder_core::{BoxError, Ctx, FiberHandle, Journal, Plugin, PluginSpec, Runtime, Service};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::app::App;
use crate::clock::Clock;
use crate::github::{BoxName, GithubPlugin, GithubService};
use crate::kernel::{Kernel, Layers, Policy, PolicyLayers};
use crate::output::{CyError, CyResult};
use crate::rootstore::RootStore;
use crate::workspace::WorkspacePlugin;

impl Service for dyn Clock {
    const NAME: &'static str = "clock";
}

/// An empty plugin config.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoConfig {}

/// The `policy-layers` plugin: provides `policy`, dispatching `policy/decide` with the kernel
/// floor as the innermost default.
pub struct PolicyLayersPlugin;

impl Plugin for PolicyLayersPlugin {
    const NAME: &'static str = "policy-layers";
    type Config = NoConfig;
    type Deps = ();

    fn provides() -> &'static [&'static str] {
        &["policy"]
    }

    fn apply(
        ctx: Ctx,
        _config: NoConfig,
        (): (),
    ) -> impl std::future::Future<Output = Result<(), BoxError>> + Send {
        let policy: Arc<dyn Policy> = Arc::new(PolicyLayers::new(ctx.clone()));
        std::future::ready(
            ctx.provide(&<dyn Policy>::key(), policy)
                .map_err(BoxError::from),
        )
    }
}

/// A running host.
pub struct Host {
    runtime: Runtime,
    plugins: Vec<FiberHandle>,
    /// The journal.
    pub journal: Arc<Journal>,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}

impl Host {
    /// Starts the host for `app`.
    ///
    /// # Errors
    ///
    /// The journal cannot be opened, a plugin config is invalid or a plugin fails to start.
    pub async fn start(app: &App) -> CyResult<Self> {
        let journal = app.journal()?;
        let runtime = Runtime::new();
        Kernel::new(app.config.kernel.clone(), Layers::default()).install(&runtime, Vec::new());
        let ctx = runtime.ctx();
        ctx.provide(&Journal::key(), journal.clone())?;
        ctx.provide(&RootStore::key(), Arc::new(app.rootstore()))?;
        ctx.provide(&<dyn Clock>::key(), app.clock.clone())?;
        if let Ok(name) = app.box_name() {
            ctx.provide(&BoxName::key(), Arc::new(BoxName(name)))?;
        }
        let mut specs = Vec::new();
        if app.config.plugin_enabled(PolicyLayersPlugin::NAME)? {
            specs.push(PluginSpec::of::<PolicyLayersPlugin>(NoConfig {}));
        }
        if app.config.plugin_enabled(WorkspacePlugin::NAME)? {
            specs.push(PluginSpec::of::<WorkspacePlugin>(NoConfig {}));
        }
        if app.config.plugin_enabled(GithubPlugin::NAME)? {
            runtime.declare_provider(GithubPlugin::NAME, GithubPlugin::provides());
            specs.push(PluginSpec::of::<GithubPlugin>(app.github_config()?));
        }
        let mut plugins = Vec::new();
        for spec in specs {
            plugins.push(ctx.load(spec).await);
        }
        Ok(Self {
            runtime,
            plugins,
            journal,
        })
    }

    /// The root context.
    #[must_use]
    pub fn ctx(&self) -> Ctx {
        self.runtime.ctx()
    }

    /// The `github` service.
    ///
    /// # Errors
    ///
    /// The plugin is disabled, waiting for something (such as a box name) or failed.
    pub fn github(&self) -> CyResult<Arc<GithubService>> {
        if let Some(g) = self.ctx().service::<GithubService>() {
            return Ok(g);
        }
        let why = self
            .plugins
            .iter()
            .find(|p| p.name() == GithubPlugin::NAME)
            .map_or_else(
                || "the github-app plugin is disabled".to_owned(),
                |p| p.ready().err().map_or_else(String::new, |e| e.to_string()),
            );
        Err(
            CyError::new("github.unavailable", format!("no `github` service: {why}")).hint(
                "import this box's App (`cy github import --box <name>`) or enable github-app",
            ),
        )
    }

    /// Disposes the runtime (in-memory effects only; durable effects stay).
    pub async fn stop(self) {
        self.runtime.dispose().await;
    }
}
