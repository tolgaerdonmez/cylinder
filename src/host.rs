//! The plugin host for one command: a `cylinder-core` runtime with the kernel's guard, the host
//! services (journal, root store, clock, box name) and the first-party plugins the owner config
//! enables (by default `github-app`, `k8s`, `policy-layers`, `project-git`, `secrets-sops`,
//! `ssh-keys` and `workspace-fs`; see
//! [`crate::plugins`]).

use std::sync::Arc;

use cylinder_core::{ConfigError, Ctx, FiberHandle, Journal, Plugin, Runtime, Service};

use crate::app::App;
use crate::clock::Clock;
use crate::github::{BoxName, GithubPlugin, GithubService};
use crate::k8s::Kube;
use crate::kernel::Kernel;
use crate::output::{CyError, CyResult};
use crate::plugins::native::{K8sPlugin, ProjectGitPlugin, catalog};
use crate::project::ProjectSource;
use crate::rootstore::RootStore;
use crate::secrets::{self, Secrets};
use crate::sshkeys::SshKeys;

impl Service for dyn Clock {
    const NAME: &'static str = "clock";
}

/// A running host.
pub struct Host {
    /// The runtime.
    pub runtime: Runtime,
    /// The kernel over the built-in and owner layers.
    pub kernel: Kernel,
    /// The loaded plugins, or the config error that stopped every plugin from starting.
    pub plugins: Result<Vec<FiberHandle>, ConfigError>,
    journal: Option<Arc<Journal>>,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}

impl Host {
    /// Starts the host for `app`, opening (and creating) the journal.
    ///
    /// # Errors
    ///
    /// The journal cannot be opened, a plugin config is invalid or a host service fails.
    pub async fn start(app: &App) -> CyResult<Self> {
        let host = Self::boot(app, Some(app.journal()?)).await?;
        if let Err(e) = &host.plugins {
            return Err(CyError::new("config.invalid", e.to_string()).hint(
                "fix the file named in the message; cylinder never guesses around bad config",
            ));
        }
        Ok(host)
    }

    /// Boots the host for `app` with `journal`, if any, keeping a plugin config error in
    /// [`Host::plugins`]. Without a journal, plugins that need one wait for it.
    ///
    /// # Errors
    ///
    /// A host service cannot be provided.
    pub async fn boot(app: &App, journal: Option<Arc<Journal>>) -> CyResult<Self> {
        let runtime = Runtime::new();
        let kernel = app.config.owner.kernel();
        kernel.install(&runtime, Vec::new());
        let ctx = runtime.ctx();
        if let Some(journal) = &journal {
            ctx.provide(&Journal::key(), journal.clone())?;
        }
        ctx.provide(&RootStore::key(), Arc::new(app.rootstore()))?;
        ctx.provide(&<dyn Clock>::key(), app.clock.clone())?;
        if let Ok(name) = app.box_name() {
            ctx.provide(&BoxName::key(), Arc::new(BoxName(name)))?;
        }
        let mut urls = toml::Table::new();
        for (id, url) in app.config.owner.urls() {
            urls.insert(id.to_string(), toml::Value::String(url));
        }
        let mut git = toml::Table::new();
        git.insert(
            "root".to_owned(),
            toml::Value::String(app.state_dir.join("projects").display().to_string()),
        );
        git.insert("urls".to_owned(), toml::Value::Table(urls));
        let mut secrets = toml::Table::new();
        secrets.insert(
            "state_dir".to_owned(),
            toml::Value::String(app.state_dir.display().to_string()),
        );
        let mut k8s = toml::Table::new();
        k8s.insert(
            "root".to_owned(),
            toml::Value::String(app.state_dir.join("root").join("k8s").display().to_string()),
        );
        let ctx = ctx
            .intercept(ProjectGitPlugin::NAME, git)
            .intercept(secrets::PLUGIN, secrets)
            .intercept(K8sPlugin::NAME, k8s);
        let plugins = catalog().load(&ctx, &app.config.owner.config).await;
        Ok(Self {
            runtime,
            kernel,
            plugins,
            journal,
        })
    }

    /// The root context.
    #[must_use]
    pub fn ctx(&self) -> Ctx {
        self.runtime.ctx()
    }

    /// The journal.
    ///
    /// # Errors
    ///
    /// The host was booted without one.
    pub fn journal(&self) -> CyResult<Arc<Journal>> {
        self.journal
            .clone()
            .ok_or_else(|| CyError::internal("the host has no journal"))
    }

    /// The `project-source` service, if a plugin provides it.
    #[must_use]
    pub fn project_source(&self) -> Option<Arc<dyn ProjectSource>> {
        self.ctx().service::<dyn ProjectSource>()
    }

    /// The `secrets` service, if a plugin provides it.
    #[must_use]
    pub fn secrets(&self) -> Option<Arc<dyn Secrets>> {
        self.ctx().service::<dyn Secrets>()
    }

    /// The `k8s` service, if a plugin provides it.
    #[must_use]
    pub fn k8s(&self) -> Option<Arc<dyn Kube>> {
        self.ctx().service::<dyn Kube>()
    }

    /// The `ssh-keys` service, if a plugin provides it.
    #[must_use]
    pub fn ssh_keys(&self) -> Option<Arc<dyn SshKeys>> {
        self.ctx().service::<dyn SshKeys>()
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
            .flatten()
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
