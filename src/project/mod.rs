//! Projects: their identity, the policy inputs read from their default branch, and acceptance.
//!
//! A project is a repository named `owner/repo`. Its policy inputs are two files on its default
//! branch, `.cylinder/policy.toml` (rules) and `.cylinder/cylinder.toml` (labels and resources),
//! read only from a commit the `project-source` service resolves itself ([`git::GitSource`] by
//! default), never from a worktree.

pub mod acceptance;
pub mod git;

use std::fmt;

use cylinder_core::{ConfigError, ConfigSet};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::kernel::capability::without_git;
use crate::kernel::{LabelRule, ProjectLayer, ProjectRules, RuleSet};

/// The project's rules, relative to the repository root.
pub const POLICY_FILE: &str = ".cylinder/policy.toml";
/// The project's manifest (labels, resources), relative to the repository root.
pub const MANIFEST_FILE: &str = ".cylinder/cylinder.toml";

/// A project name, `owner/repo`, as it was written. Two names are the same project whatever their
/// case, as on GitHub.
#[derive(Debug, Clone, Serialize)]
#[serde(transparent)]
pub struct ProjectId(String);

impl PartialEq for ProjectId {
    fn eq(&self, other: &Self) -> bool {
        self.is(&other.0)
    }
}

impl Eq for ProjectId {}

impl std::hash::Hash for ProjectId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.to_ascii_lowercase().hash(state);
    }
}

impl PartialOrd for ProjectId {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ProjectId {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .to_ascii_lowercase()
            .cmp(&other.0.to_ascii_lowercase())
    }
}

fn segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl ProjectId {
    /// Parses `owner/repo` (each part `[A-Za-z0-9._-]+`, not `.`/`..`, not starting with `-`). A trailing
    /// `.git` is not part of the name.
    ///
    /// # Errors
    ///
    /// What is wrong with the name.
    pub fn parse(s: &str) -> Result<Self, String> {
        let name = without_git(s);
        match name.split_once('/') {
            Some((owner, repo)) if segment(owner) && segment(repo) && without_git(repo) == repo => {
                Ok(Self(name.to_owned()))
            }
            _ => Err(format!(
                "invalid project `{}`: expected owner/repo with [A-Za-z0-9._-] parts",
                s.chars().take(80).collect::<String>()
            )),
        }
    }

    /// `owner/repo`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `name` is this project.
    #[must_use]
    pub fn is(&self, name: &str) -> bool {
        self.0.eq_ignore_ascii_case(name)
    }

    /// The owner part.
    #[must_use]
    pub fn owner(&self) -> &str {
        self.0.split_once('/').map_or("", |(o, _)| o)
    }

    /// The repository part.
    #[must_use]
    pub fn repo(&self) -> &str {
        self.0.split_once('/').map_or("", |(_, r)| r)
    }
}

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The policy inputs read from one resolved commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectInputs {
    /// The commit the files were read from.
    pub commit: String,
    /// `.cylinder/policy.toml`, if present.
    pub policy: Option<String>,
    /// `.cylinder/cylinder.toml`, if present.
    pub manifest: Option<String>,
    /// Why these inputs may be out of date (the remote could not be reached), if they may be.
    pub stale: Option<String>,
}

/// The content hash of a project's policy inputs (see the implementation plan, D4).
#[must_use]
pub fn content_hash(policy: Option<&str>, manifest: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"cylinder-project-inputs/1\n");
    for (name, text) in [(POLICY_FILE, policy), (MANIFEST_FILE, manifest)] {
        hasher.update(name.as_bytes());
        hasher.update(b"\n");
        match text {
            None => hasher.update(b"-\n"),
            Some(t) => {
                hasher.update(format!("{}\n", t.len()).as_bytes());
                hasher.update(t.as_bytes());
            }
        }
    }
    hasher.finalize().iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectSection {
    #[serde(default)]
    resources: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default)]
    project: ProjectSection,
    #[serde(default)]
    label: Vec<LabelRule>,
}

fn valid_pattern(p: &str) -> bool {
    !p.is_empty()
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-' | b'*'))
}

impl ProjectInputs {
    /// The content hash of the two files.
    #[must_use]
    pub fn hash(&self) -> String {
        content_hash(self.policy.as_deref(), self.manifest.as_deref())
    }

    /// Whether either file is present.
    #[must_use]
    pub fn present(&self) -> bool {
        self.policy.is_some() || self.manifest.is_some()
    }

    fn label(&self, project: &ProjectId, file: &str) -> String {
        let short: String = self.commit.chars().take(12).collect();
        format!("{project}@{short}:{file}")
    }

    /// Parses both files into the project's rules.
    ///
    /// # Errors
    ///
    /// A syntax or validation error located by `<project>@<commit>:<file>` and line.
    pub fn rules(&self, project: &ProjectId) -> Result<ProjectRules, ConfigError> {
        let mut rules = match &self.policy {
            Some(text) => RuleSet::from_toml(&self.label(project, POLICY_FILE), text)?,
            None => RuleSet::default(),
        };
        let manifest: Manifest = match &self.manifest {
            Some(text) => {
                let file = self.label(project, MANIFEST_FILE);
                let set = ConfigSet::from_sources(&[(file.as_str(), text.as_str())])?;
                let manifest: Manifest = set.get("")?;
                if let Some(bad) = manifest
                    .project
                    .resources
                    .iter()
                    .find(|p| !valid_pattern(p))
                {
                    return Err(ConfigError {
                        file: Some(file),
                        line: None,
                        path: "project.resources".to_owned(),
                        message: format!("resource pattern `{bad}` must be [A-Za-z0-9._/*-]"),
                    });
                }
                manifest
            }
            None => Manifest::default(),
        };
        rules.labels = manifest.label;
        Ok(ProjectRules {
            rules,
            resources: manifest.project.resources,
            hash: self.hash(),
            present: self.present(),
        })
    }
}

/// Resolves a project's default-branch policy inputs.
pub trait ProjectSource: Send + Sync {
    /// The inputs at the head of `project`'s default branch. With `offline`, only what was
    /// resolved before is used.
    fn resolve(
        &self,
        project: &ProjectId,
        offline: bool,
    ) -> BoxFuture<'static, Result<ProjectInputs, String>>;

    /// Whether a commit of `project` was read before, so that its policy can be known without the
    /// network.
    fn known(&self, project: &ProjectId) -> bool;

    /// The text of `path` (under `.cylinder/`) at `commit`, a commit this source resolved
    /// earlier; `Ok(None)` when the file is absent. The default refuses, so a source that
    /// cannot read files makes secret reads fail.
    fn file(
        &self,
        project: &ProjectId,
        commit: &str,
        path: &str,
    ) -> BoxFuture<'static, Result<Option<String>, String>> {
        let _ = (commit, path);
        let message = format!("the project source for {project} cannot read files");
        Box::pin(async move { Err(message) })
    }
}

/// Whether `path` may be read through [`ProjectSource::file`]: under `.cylinder/`, without `.`
/// or `..` segments.
#[must_use]
pub fn readable_path(path: &str) -> bool {
    path.strip_prefix(".cylinder/").is_some_and(|rest| {
        rest.split('/').all(|s| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
    })
}

cylinder_core::service!(pub dyn ProjectSource => "project-source", ProjectSourceExt::project_source);

/// The kernel's project layer from resolved inputs and the accepted inputs, if any.
///
/// Unresolvable or malformed current inputs, and accepted inputs that no longer parse, make the
/// layer unusable, which denies every decision for the project.
#[must_use]
pub fn layer(
    project: &ProjectId,
    current: &Result<ProjectInputs, String>,
    accepted: Option<&ProjectInputs>,
) -> ProjectLayer {
    let accepted = accepted.map(|a| {
        a.rules(project)
            .map_err(|e| format!("the accepted policy no longer parses: {e}"))
    });
    let (candidate, accepted) = match (current, accepted) {
        (Err(e), _) => (Err(e.clone()), None),
        (Ok(_), Some(Err(e))) => (Err(e), None),
        (Ok(inputs), accepted) => (
            inputs.rules(project).map_err(|e| e.to_string()),
            accepted.and_then(Result::ok),
        ),
    };
    ProjectLayer {
        name: project.as_str().to_owned(),
        candidate,
        accepted,
    }
}
