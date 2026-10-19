//! The first-party plugins `cy` loads from configuration.
//!
//! - `policy-layers` provides `policy`: it dispatches `policy/decide` with the kernel's floor as
//!   the innermost default.
//! - `project-git` provides `project-source` through private bare repositories. The host
//!   intercepts its config with the state directory and the owner's URL overrides.
//! - `workspace-fs` ([`WorkspacePlugin`]) compensates grant workspaces.
//! - `github-app` ([`GithubPlugin`]) provides `github`.
//!
//! All are ordinary plugins: disabling one and providing its service from another plugin works.
//! [`crate::host::Host`] boots them.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use cylinder_core::{BoxError, Catalog, Ctx, Plugin, Service};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::github::GithubPlugin;
use crate::kernel::{Policy, PolicyLayers};
use crate::project::git::GitSource;
use crate::project::{ProjectId, ProjectSource};
use crate::workspace::WorkspacePlugin;

/// No settings.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoConfig {}

/// The `policy-layers` plugin.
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
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let policy = Arc::new(PolicyLayers::new(ctx.clone())) as Arc<dyn Policy>;
        std::future::ready(
            ctx.provide(&<dyn Policy>::key(), policy)
                .map_err(Into::into),
        )
    }
}

/// `project-git` settings.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectGitConfig {
    /// Where the private repositories live (`<state>/projects`).
    #[serde(default)]
    pub root: Option<String>,
    /// Canonical URL overrides by project.
    #[serde(default)]
    pub urls: BTreeMap<String, String>,
}

/// The `project-git` plugin.
pub struct ProjectGitPlugin;

impl Plugin for ProjectGitPlugin {
    const NAME: &'static str = "project-git";
    type Config = ProjectGitConfig;
    type Deps = ();

    fn provides() -> &'static [&'static str] {
        &["project-source"]
    }

    fn apply(
        ctx: Ctx,
        config: ProjectGitConfig,
        (): (),
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let result = (|| -> Result<(), BoxError> {
            let root = config
                .root
                .ok_or("project-git needs `root`, the directory for its repositories")?;
            let mut urls = BTreeMap::new();
            for (name, url) in config.urls {
                urls.insert(ProjectId::parse(&name)?, url);
            }
            let source =
                Arc::new(GitSource::new(PathBuf::from(root), urls)) as Arc<dyn ProjectSource>;
            ctx.provide(&<dyn ProjectSource>::key(), source)?;
            Ok(())
        })();
        std::future::ready(result)
    }
}

/// Every first-party plugin.
#[must_use]
pub fn catalog() -> Catalog {
    let mut catalog = Catalog::new();
    catalog.register::<GithubPlugin>();
    catalog.register::<PolicyLayersPlugin>();
    catalog.register::<ProjectGitPlugin>();
    catalog.register::<WorkspacePlugin>();
    catalog
}
