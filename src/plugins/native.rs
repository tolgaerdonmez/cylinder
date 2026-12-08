//! The first-party (native) plugins `cy` loads from configuration.
//!
//! - `policy-layers` provides `policy`: it dispatches `policy/decide` with the kernel's floor as
//!   the innermost default.
//! - `project-git` provides `project-source` through private bare repositories. The host
//!   intercepts its config with the state directory and the owner's URL overrides.
//! - `secrets-sops` provides `secrets`: granted keys from sops files on the resolved default
//!   branch, verified against the owner-signed manifest. The host intercepts its config with the
//!   state directory.
//! - `k8s` provides `k8s`: view kubeconfigs minted from a verified minter credential. The host
//!   intercepts its config with its root directory under the state directory.
//! - `ssh-keys` provides `ssh-keys`: the box's own SSH keys and their registration.
//! - `workspace-fs` ([`WorkspacePlugin`]) compensates grant workspaces.
//! - `boxes-ssh` ([`crate::boxes::BoxesPlugin`]) provides `boxes`: remote boxes over SSH.
//! - `github-app` ([`GithubPlugin`]) provides `github`.
//!
//! All are ordinary plugins: disabling one and providing its service from another plugin works.
//! [`crate::host::Host`] boots them.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use cylinder_core::{BoxError, Catalog, Ctx, Inject, Plugin, Service};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::github::GithubPlugin;
use crate::k8s::{self, Kube, KubectlProvider, MAX_DURATION_SECS, Role};
use crate::kernel::{Policy, PolicyLayers};
use crate::project::git::GitSource;
use crate::project::{ProjectId, ProjectSource};
use crate::secrets::sops::Sops;
use crate::secrets::{self, Secrets, SecretsConfig, SopsSecrets};
use crate::sshkeys::{FileKeys, SshKeys};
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

/// What `secrets-sops` injects.
#[derive(Inject)]
pub struct SecretsDeps {
    source: Arc<dyn ProjectSource>,
}

/// The `secrets-sops` plugin: provides `secrets` from sops files verified against the
/// owner-signed manifest.
pub struct SecretsSopsPlugin;

impl Plugin for SecretsSopsPlugin {
    const NAME: &'static str = secrets::PLUGIN;
    type Config = SecretsConfig;
    type Deps = SecretsDeps;

    fn provides() -> &'static [&'static str] {
        &["secrets"]
    }

    fn apply(
        ctx: Ctx,
        config: SecretsConfig,
        deps: SecretsDeps,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let result = (|| -> Result<(), BoxError> {
            let state_dir = config
                .state_dir
                .clone()
                .ok_or("secrets-sops needs `state_dir`, the cylinder state directory")?;
            let owner_key = match &config.owner_key {
                Some(_) => Some(config.owner_verifying_key()?),
                None => None,
            };
            let provider = SopsSecrets::new(
                deps.source,
                Sops::new(config.sops_program()),
                PathBuf::from(state_dir),
                config.identity,
                owner_key,
            );
            ctx.provide(
                &<dyn Secrets>::key(),
                Arc::new(provider) as Arc<dyn Secrets>,
            )?;
            Ok(())
        })();
        std::future::ready(result)
    }
}

fn default_kubectl() -> String {
    "kubectl".to_owned()
}

fn default_max_duration() -> u32 {
    MAX_DURATION_SECS
}

/// `k8s` settings.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct K8sConfig {
    /// Where minter root files and kubectl's private cache live (`<state>/root/k8s`).
    #[serde(default)]
    pub root: Option<String>,
    /// The `kubectl` program.
    #[serde(default = "default_kubectl")]
    pub kubectl: String,
    /// The longest view token in seconds; at most 3600.
    #[serde(default = "default_max_duration")]
    pub max_duration_secs: u32,
    /// Named roles (`k8s:<cluster>#<name>`), each minted as `agent-<name>`; see [`Role`].
    #[serde(default, deserialize_with = "roles")]
    pub roles: BTreeMap<String, Role>,
}

/// Reads `roles`, refusing any declaration [`k8s::check_role`] refuses.
fn roles<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Role>, D::Error> {
    let roles = BTreeMap::<String, Role>::deserialize(d)?;
    for (name, role) in &roles {
        k8s::check_role(name, role).map_err(serde::de::Error::custom)?;
    }
    Ok(roles)
}

/// The `k8s` plugin.
pub struct K8sPlugin;

impl Plugin for K8sPlugin {
    const NAME: &'static str = "k8s";
    type Config = K8sConfig;
    type Deps = ();

    fn provides() -> &'static [&'static str] {
        &["k8s"]
    }

    fn apply(
        ctx: Ctx,
        config: K8sConfig,
        (): (),
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let result = (|| -> Result<(), BoxError> {
            let root = config
                .root
                .ok_or("k8s needs `root`, the directory for its root files")?;
            let provider = Arc::new(KubectlProvider::new(
                config.kubectl,
                PathBuf::from(root),
                config.max_duration_secs,
                config.roles,
            )) as Arc<dyn Kube>;
            ctx.provide(&<dyn Kube>::key(), provider)?;
            Ok(())
        })();
        std::future::ready(result)
    }
}

fn default_gh() -> String {
    "gh".to_owned()
}

/// `ssh-keys` settings.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SshKeysConfig {
    /// This box's name, used when `--box` is not given.
    #[serde(default)]
    pub r#box: Option<String>,
    /// The key directory; default `~/.ssh`.
    #[serde(default)]
    pub dir: Option<String>,
    /// The `gh` program, run with the owner's login.
    #[serde(default = "default_gh")]
    pub gh: String,
}

/// The `ssh-keys` plugin.
pub struct SshKeysPlugin;

impl Plugin for SshKeysPlugin {
    const NAME: &'static str = "ssh-keys";
    type Config = SshKeysConfig;
    type Deps = ();

    fn provides() -> &'static [&'static str] {
        &["ssh-keys"]
    }

    fn apply(
        ctx: Ctx,
        config: SshKeysConfig,
        (): (),
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let result = (|| -> Result<(), BoxError> {
            let dir = config.dir.map(PathBuf::from).or_else(|| {
                std::env::var_os("HOME")
                    .filter(|h| !h.is_empty())
                    .map(|h| PathBuf::from(h).join(".ssh"))
            });
            let keys = Arc::new(FileKeys::new(dir, config.gh, config.r#box)) as Arc<dyn SshKeys>;
            ctx.provide(&<dyn SshKeys>::key(), keys)?;
            Ok(())
        })();
        std::future::ready(result)
    }
}

/// Every first-party plugin.
#[must_use]
pub fn catalog() -> Catalog {
    let mut catalog = Catalog::new();
    catalog.register::<crate::boxes::BoxesPlugin>();
    catalog.register::<GithubPlugin>();
    catalog.register::<K8sPlugin>();
    catalog.register::<PolicyLayersPlugin>();
    catalog.register::<ProjectGitPlugin>();
    catalog.register::<SecretsSopsPlugin>();
    catalog.register::<SshKeysPlugin>();
    catalog.register::<WorkspacePlugin>();
    catalog
}
