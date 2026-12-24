//! Owner configuration, policy decisions for projects, the built-in policy tables per requester
//! role (requirements P-2) and grant-level escalation.
//!
//! The owner config directory holds two files:
//!
//! - `cylinder.toml`: `[kernel]`, `[plugins.<name>]`, `[projects."owner/repo"] url = "..."` (the
//!   canonical URL override) and `[[label]]` entries. It is layered over a built-in
//!   `cylinder.toml` that enables the first-party plugins.
//! - `policy.toml`: the owner's `[[rule]]` entries.
//!
//! A missing file is an empty layer; a malformed one fails with file and line. The grant settings
//! in `cylinder.toml` (`box`, `[identity]`, `[workspace]`, `[grants]`, `[profiles]`) are read by
//! [`crate::config::Config`].
//!
//! Rules match canonical capability strings `provider:resource#access` with `*` wildcards; the
//! most specific match wins within a layer (see [`crate::kernel::RuleSet::best_with`]). Anything
//! no rule matches gets the kernel fallback, `strong`.

use std::collections::BTreeMap;
use std::path::Path;

use cylinder_core::{ConfigError, ConfigSet, Store};
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::kernel::{
    Capability, Kernel, KernelConfig, LabelRule, Layers, ProjectLayer, ProjectState, Requester,
    Rule, RuleSet, Verdict, builtin,
};
use crate::project::acceptance::{self, Accepted};
use crate::project::{self, ProjectId, ProjectInputs, ProjectSource};

/// The owner's main config file in the config directory.
pub const OWNER_CONFIG: &str = "cylinder.toml";
/// The owner's rule file in the config directory.
pub const OWNER_POLICY: &str = "policy.toml";
/// The label of the built-in config layer.
pub const BUILTIN_LABEL: &str = "built-in cylinder.toml";
/// The built-in config layer: the first-party plugins enabled by default.
pub const BUILTIN_CONFIG: &str = "[plugins.boxes-ssh]\n[plugins.github-app]\n[plugins.k8s]\n\
                                  [plugins.project-git]\n[plugins.secrets-sops]\n\
                                  [plugins.ssh-keys]\n[plugins.workspace-fs]\n";

/// An owner `[projects."owner/repo"]` entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectEntry {
    /// The canonical URL to resolve the project's default branch from.
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerFile {
    #[serde(default)]
    kernel: KernelConfig,
    #[serde(default)]
    #[expect(
        dead_code,
        reason = "validated as a table here, read by the plugin catalog"
    )]
    plugins: toml::Table,
    #[serde(default)]
    projects: BTreeMap<String, ProjectEntry>,
    #[serde(default)]
    label: Vec<LabelRule>,
    // Read by `crate::config::Config`.
    #[serde(default, rename = "box")]
    _box_name: Option<IgnoredAny>,
    #[serde(default, rename = "identity")]
    _identity: Option<IgnoredAny>,
    #[serde(default, rename = "workspace")]
    _workspace: Option<IgnoredAny>,
    #[serde(default, rename = "grants")]
    _grants: Option<IgnoredAny>,
    #[serde(default, rename = "profiles")]
    _profiles: Option<IgnoredAny>,
    #[serde(default, rename = "priv")]
    _privileged: Option<IgnoredAny>,
    // Read by `crate::plugins::trust::OwnerConfig`.
    #[serde(default, rename = "trust")]
    _trust: Option<IgnoredAny>,
    #[serde(default, rename = "sources")]
    _sources: Option<IgnoredAny>,
    #[serde(default, rename = "indexes")]
    _indexes: Option<IgnoredAny>,
}

/// The owner's configuration.
#[derive(Debug)]
pub struct Owner {
    /// The layered `cylinder.toml` (built-in, then the owner's without pinned third-party
    /// plugins), for the native plugin catalog.
    pub config: ConfigSet,
    /// The `[kernel]` section.
    pub kernel: KernelConfig,
    /// The `[projects]` table.
    pub projects: BTreeMap<ProjectId, ProjectEntry>,
    /// The owner's rules and labels.
    pub rules: RuleSet,
    /// Whether the config pins any installed plugin; without one, no command looks for guards.
    pub pinned: bool,
}

fn read(dir: &Path, name: &str) -> Result<Option<(String, String)>, ConfigError> {
    let path = dir.join(name);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some((path.display().to_string(), text))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ConfigError {
            file: Some(path.display().to_string()),
            line: None,
            path: String::new(),
            message: e.to_string(),
        }),
    }
}

/// `text` without its pinned plugin entries, if it has any.
fn without_pinned(text: &str) -> Option<String> {
    let mut table: toml::Table = toml::from_str(text).ok()?;
    let plugins = table.get_mut("plugins")?.as_table_mut()?;
    let before = plugins.len();
    plugins.retain(|_, entry| entry.get("hash").is_none());
    (plugins.len() != before).then(|| toml::to_string(&table).unwrap_or_default())
}

impl Owner {
    /// Reads `cylinder.toml` and `policy.toml` from the owner config directory, if any.
    ///
    /// # Errors
    ///
    /// An unreadable or malformed file, located by file and line.
    pub fn load(dir: Option<&Path>) -> Result<Self, ConfigError> {
        fn pair(p: Option<&(String, String)>) -> Option<(&str, &str)> {
            p.map(|(f, t)| (f.as_str(), t.as_str()))
        }
        let (config, policy) = match dir {
            Some(dir) => (read(dir, OWNER_CONFIG)?, read(dir, OWNER_POLICY)?),
            None => (None, None),
        };
        Self::from_sources(pair(config.as_ref()), pair(policy.as_ref()))
    }

    /// Builds the owner config from `(file label, text)` of `cylinder.toml` and `policy.toml`.
    ///
    /// # Errors
    ///
    /// A malformed file, located by file and line.
    pub fn from_sources(
        config: Option<(&str, &str)>,
        policy: Option<(&str, &str)>,
    ) -> Result<Self, ConfigError> {
        let mut sources = vec![(BUILTIN_LABEL, BUILTIN_CONFIG)];
        sources.extend(config);
        let set = ConfigSet::from_sources(&sources)?;
        let file: OwnerFile = set.get("")?;
        // Pinned third-party plugins (`[plugins.<name>] hash = …`) load through
        // `crate::plugins::Session`, not the native catalog.
        let rest = config.and_then(|(f, t)| without_pinned(t).map(|t| (f, t)));
        let pinned = rest.is_some();
        let set = match rest {
            Some((f, text)) => {
                ConfigSet::from_sources(&[(BUILTIN_LABEL, BUILTIN_CONFIG), (f, &text)])?
            }
            None => set,
        };
        let mut projects = BTreeMap::new();
        for (name, entry) in file.projects {
            let id = ProjectId::parse(&name).map_err(|message| ConfigError {
                file: config.map(|(f, _)| f.to_owned()),
                line: None,
                path: format!("projects.{name}"),
                message,
            })?;
            projects.insert(id, entry);
        }
        let rules = match policy {
            Some((file, text)) => RuleSet::from_toml(file, text)?,
            None => RuleSet::default(),
        }
        .with_labels(file.label);
        Ok(Self {
            config: set,
            kernel: file.kernel,
            projects,
            rules,
            pinned,
        })
    }

    /// The kernel that decides for `role`. Every command builds it here, so that they all answer
    /// the same; the projects' own rules join it in [`crate::scope::Decider`].
    #[must_use]
    pub fn kernel(&self, role: Requester) -> Kernel {
        Kernel::new(self.kernel.clone(), layers(role, &self.rules))
    }

    /// The canonical URL overrides from `[projects]`.
    #[must_use]
    pub fn urls(&self) -> BTreeMap<ProjectId, String> {
        self.projects
            .iter()
            .filter_map(|(id, e)| e.url.clone().map(|u| (id.clone(), u)))
            .collect()
    }
}

/// A project's resolved policy inputs, its accepted content and the resulting kernel layer.
#[derive(Debug, Clone)]
pub struct ProjectView {
    /// The project.
    pub id: ProjectId,
    /// The current default-branch inputs, or why they could not be resolved.
    pub current: Result<ProjectInputs, String>,
    /// The accepted content, if any.
    pub accepted: Option<Accepted>,
    /// The kernel's project layer.
    pub layer: ProjectLayer,
}

impl ProjectView {
    /// Resolves `id` through `source` and reads its accepted content from `store`.
    ///
    /// # Errors
    ///
    /// The acceptance table cannot be read.
    pub async fn resolve(
        source: &dyn ProjectSource,
        store: Option<&Store>,
        id: &ProjectId,
        offline: bool,
    ) -> Result<Self, String> {
        let current = source.resolve(id, offline).await;
        let accepted = match store {
            Some(store) => acceptance::load(store, id).map_err(|e| e.to_string())?,
            None => None,
        };
        let layer = project::layer(
            id,
            &current,
            accepted.as_ref().map(Accepted::inputs).as_ref(),
        );
        Ok(Self {
            id: id.clone(),
            current,
            accepted,
            layer,
        })
    }

    /// The project's policy state: [`ProjectState::Unresolved`] when the current inputs could
    /// not be resolved, else the layer's state.
    #[must_use]
    pub fn state(&self) -> ProjectState {
        if self.current.is_err() {
            ProjectState::Unresolved
        } else {
            self.layer.state()
        }
    }

    /// Why the project's policy is unusable, if it is.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.layer.candidate.as_ref().err().map(String::as_str)
    }
}

fn rules(table: &[(&str, Verdict)]) -> RuleSet {
    RuleSet::of(
        table
            .iter()
            .map(|(capability, verdict)| Rule::new(capability, *verdict))
            .collect(),
    )
}

/// The built-in rules for the orchestrator. Nothing here is `word`, the level it may approve
/// itself: that comes from [`grant_floor`], from [`job`] and from the owner's rules.
#[must_use]
pub fn orchestrator() -> RuleSet {
    use Verdict::{Auto, Deny, Strong};
    rules(&[
        // Reads.
        ("github:*#*=read", Auto),
        ("github:*#metadata=read", Auto),
        // Writes to the worker's own repositories (more than one repository escalates, below).
        ("github:*#contents=write", Auto),
        ("github:*#pull-requests=write", Auto),
        ("github:*#issues=write", Auto),
        // A workflow can read the repository's CI secrets, so only the owner allows changing one.
        ("github:*#workflows=write", Strong),
        ("github:*#resume", Strong),
        ("github:*#administration=*", Deny),
        ("k8s:*#view", Auto),
        ("k8s:*#cluster-admin", Strong),
        // Files under `agent` in any project (`<owner>/<repo>/agent/…/<key>`); a deeper
        // `…/<x>/agent/…` file is more specific and needs the owner, like every other secret.
        ("secret:*/*/agent/*#read", Auto),
        ("secret:*/*/*/agent/*#read", Strong),
        ("secret:*#read", Strong),
        ("deploy:*#*", Strong),
        ("hetzner:*#write", Strong),
        ("money:*#*", Strong),
        ("plugin:*#install", Strong),
        ("plugin:*#upgrade", Strong),
        ("policy:*#accept", Strong),
        ("*#delete", Strong),
    ])
}

/// The built-in rules for a job asking for more (escalation): an orchestrator may approve
/// reads, only the owner writes, and administration is never granted.
#[must_use]
pub fn job() -> RuleSet {
    use Verdict::{Deny, Strong, Word};
    rules(&[
        ("github:*#*=read", Word),
        ("github:*#*=write", Strong),
        ("github:*#administration=*", Deny),
    ])
}

/// The rule layers for `role`: the built-in table with the kernel's built-in rules, and the
/// owner's rules that apply to it.
#[must_use]
pub fn layers(role: Requester, owner: &RuleSet) -> Layers {
    let mut builtin = match role {
        Requester::Orchestrator => orchestrator(),
        Requester::Job => job(),
    };
    let mut owner = owner.for_role(role);
    if role == Requester::Job {
        // What a job asks for is never granted at once. A rule written for everyone means the
        // orchestrator when it loosens; only one that names jobs loosens for them.
        owner
            .rules
            .retain(|r| r.requester == Some(Requester::Job) || r.verdict >= Verdict::Strong);
    }
    builtin.rules.extend(builtin::rules().rules);
    Layers {
        builtin,
        owner,
        project: None,
    }
}

/// Grant-level rules on top of the per-capability verdicts: a write grant spanning more than
/// one repository, or a maximum lifetime past the policy maximum, needs at least `word`.
#[must_use]
pub fn grant_floor(capabilities: &[Capability], max_ttl_ms: i64, policy_max_ms: i64) -> Verdict {
    let mut written: Vec<&str> = capabilities
        .iter()
        .filter(|c| c.provider() == "github" && c.access().ends_with("=write"))
        .map(Capability::resource)
        .collect();
    written.sort_unstable();
    written.dedup();
    if written.len() > 1 || max_ttl_ms > policy_max_ms {
        Verdict::Word
    } else {
        Verdict::Auto
    }
}

/// Why a grant got its floor, for summaries.
#[must_use]
pub fn grant_floor_reason(
    capabilities: &[Capability],
    max_ttl_ms: i64,
    policy_max_ms: i64,
) -> Option<String> {
    let mut written: Vec<&str> = capabilities
        .iter()
        .filter(|c| c.provider() == "github" && c.access().ends_with("=write"))
        .map(Capability::resource)
        .collect();
    written.sort_unstable();
    written.dedup();
    if written.len() > 1 {
        Some(format!("writes to {} repositories", written.len()))
    } else if max_ttl_ms > policy_max_ms {
        Some("lifetime past the policy maximum".to_owned())
    } else {
        None
    }
}
