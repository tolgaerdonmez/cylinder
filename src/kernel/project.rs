//! The project layer: a project's current rules, its accepted rules, and how they combine.
//!
//! Project files live where agents write, so until the owner accepts their exact content they
//! can only tighten: the verdict under unaccepted content is the strictest of the verdict without
//! any project input, the verdict with the project's labels and every matching project rule.
//! While an accepted content exists and differs, the verdict is the stricter of that and the
//! verdict under the accepted content, so removing a rule or a label loosens nothing.

use std::collections::BTreeSet;

use serde::Serialize;

use super::Capability;
use super::rules::{RuleSet, matches_resource};
use super::verdict::Verdict;

/// One parsed version of a project's policy inputs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectRules {
    /// The project's rules and labels.
    pub rules: RuleSet,
    /// Extra resource patterns the project owns, beyond `owner/repo` and `owner/repo/*`.
    pub resources: Vec<String>,
    /// The content hash of the files these rules came from.
    pub hash: String,
    /// Whether any project file was present.
    pub present: bool,
}

/// Where a project's policy stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectState {
    /// The current content is the accepted content.
    Accepted,
    /// The current content differs from the accepted content, or nothing is accepted yet while
    /// project files exist.
    AwaitingAcceptance,
    /// No project files and nothing accepted.
    NoProjectPolicy,
    /// The current content could not be parsed or validated.
    Malformed,
    /// The current content could not be resolved (the remote is unreachable and nothing was
    /// fetched before). Set by callers that know why the layer is unusable.
    Unresolved,
}

impl std::fmt::Display for ProjectState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Accepted => "accepted",
            Self::AwaitingAcceptance => "awaiting acceptance",
            Self::NoProjectPolicy => "no project policy",
            Self::Malformed => "malformed",
            Self::Unresolved => "unresolved",
        })
    }
}

/// A project's layer: its current content (or why it is unusable) and its accepted content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectLayer {
    /// The project, `owner/repo`.
    pub name: String,
    /// The current default-branch content, or the located reason it cannot be used.
    pub candidate: Result<ProjectRules, String>,
    /// The last content the owner accepted.
    pub accepted: Option<ProjectRules>,
}

impl ProjectLayer {
    /// The project's state.
    #[must_use]
    pub fn state(&self) -> ProjectState {
        match (&self.candidate, &self.accepted) {
            (Err(_), _) => ProjectState::Malformed,
            (Ok(c), Some(a)) if a.hash == c.hash => ProjectState::Accepted,
            (Ok(c), None) if !c.present => ProjectState::NoProjectPolicy,
            (Ok(_), _) => ProjectState::AwaitingAcceptance,
        }
    }

    /// Whether `capability` lies inside the project's resources under `rules`.
    #[must_use]
    pub fn covers(&self, rules: &ProjectRules, capability: &Capability) -> bool {
        let resource = capability.resource();
        let own = resource
            .get(..self.name.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(&self.name))
            && matches!(resource.as_bytes().get(self.name.len()), None | Some(b'/'));
        own || rules
            .resources
            .iter()
            .any(|p| matches_resource(p, capability))
    }
}

/// The base layers a project layer is evaluated over.
pub(super) struct Base<'a> {
    pub builtin: &'a RuleSet,
    pub owner: &'a RuleSet,
    pub fallback: Verdict,
}

/// A verdict with the labels that produced it.
pub(super) struct Eval {
    pub verdict: Verdict,
    pub labels: BTreeSet<String>,
}

impl Base<'_> {
    fn base_labels(&self, capability: &str) -> BTreeSet<String> {
        let mut labels = self.builtin.labels_for(capability);
        labels.extend(self.owner.labels_for(capability));
        labels
    }

    /// The owner's best rule, else the built-in one: its verdict and whether it is locked.
    ///
    /// A locked built-in rule stricter than the owner's yields only to an owner rule requiring
    /// all of its labels: the owner unlocks it explicitly, never by a broad rule.
    fn base(&self, capability: &str, labels: &BTreeSet<String>) -> (Verdict, bool) {
        let owner = self.owner.best_with(capability, labels);
        let builtin = self.builtin.best_with(capability, labels);
        match (owner, builtin) {
            (Some(o), Some(b))
                if b.locked
                    && b.verdict > o.verdict
                    && !b.labels.iter().all(|l| o.labels.contains(l)) =>
            {
                (b.verdict, true)
            }
            (Some(r), _) | (None, Some(r)) => (r.verdict, r.locked),
            (None, None) => (self.fallback, false),
        }
    }

    /// The verdict without any project input.
    pub fn plain(&self, capability: &str) -> Eval {
        let labels = self.base_labels(capability);
        Eval {
            verdict: self.base(capability, &labels).0,
            labels,
        }
    }

    /// The verdict under one version of the project's inputs.
    pub fn eval(
        &self,
        layer: &ProjectLayer,
        rules: &ProjectRules,
        capability: &str,
        parsed: Option<&Capability>,
        trusted: bool,
    ) -> Eval {
        let plain = self.plain(capability);
        if !parsed.is_some_and(|c| layer.covers(rules, c)) {
            return plain;
        }
        let mut labels = plain.labels.clone();
        labels.extend(rules.rules.labels_for(capability));
        let (with, locked) = self.base(capability, &labels);
        let verdict = if trusted {
            match rules.rules.best_with(capability, &labels) {
                Some(rule) if rule.verdict > with || !locked => rule.verdict,
                _ => with,
            }
        } else {
            rules
                .rules
                .matching(capability, &labels)
                .into_iter()
                .fold(plain.verdict.stricter(with), |v, r| v.stricter(r.verdict))
        };
        Eval { verdict, labels }
    }
}
