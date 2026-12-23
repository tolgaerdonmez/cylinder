//! The kernel: rules that hold whatever plugins are installed.
//!
//! - A capability is parsed before anything else sees it; an unparsable one is denied.
//! - The account allowlist (`[kernel.accounts]`) denies resources of unlisted accounts.
//! - The verdict comes from the rule layers (built-in → owner → project, see [`project`]
//!   for how project content can only tighten). No plugin takes part in it; the guards of installed
//!   plugins are asked afterwards and can only tighten (see [`crate::scope::Decider::review`]).
//! - Approving `strong` needs a factor record; approving `word` needs an orchestrator's
//!   recorded reason or a factor record.

pub mod builtin;
pub mod capability;
pub mod project;
pub mod prompt;
pub mod rules;
pub mod verdict;

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde::de::IgnoredAny;

pub use capability::{Capability, CapabilityError};
pub use project::{ProjectLayer, ProjectRules, ProjectState};
pub use rules::{LabelRule, Requester, Rule, RuleSet};
pub use verdict::Verdict;

use crate::plugins::kinds::Offered;

/// The verdict for a capability no rule matches. Fail safe until the default tables (V2) land.
pub const FALLBACK: Verdict = Verdict::Strong;

/// The `[kernel]` section of the owner config.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "KernelSection")]
pub struct KernelConfig {
    /// Allowed accounts per provider; a provider listed here denies every other account.
    pub accounts: BTreeMap<String, Vec<String>>,
}

/// `[kernel]` as it may be written, with the keys that are gone.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KernelSection {
    #[serde(default)]
    accounts: BTreeMap<String, Vec<String>>,
    allow_policy_replacement: Option<IgnoredAny>,
    policy_provider: Option<IgnoredAny>,
    approvals_provider: Option<IgnoredAny>,
}

impl TryFrom<KernelSection> for KernelConfig {
    type Error = String;

    /// Refuses the keys that let a plugin replace a part of cylinder, so that nobody believes a
    /// replacement is in force.
    fn try_from(section: KernelSection) -> Result<Self, String> {
        let gone = [
            ("allow_policy_replacement", section.allow_policy_replacement),
            ("policy_provider", section.policy_provider),
            ("approvals_provider", section.approvals_provider),
        ];
        match gone.iter().find(|(_, value)| value.is_some()) {
            Some((key, _)) => Err(format!(
                "`[kernel] {key}` is gone: a plugin can no longer replace a part of cylinder; \
                 remove the line"
            )),
            None => Ok(Self {
                accounts: section.accounts,
            }),
        }
    }
}

/// Proof that an owner factor verified the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactorRecord {
    /// The factor, such as `tty-passphrase`.
    pub factor: String,
    /// Unix milliseconds.
    pub verified_at: i64,
}

/// What an approval brings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Approval {
    /// The owner factor, required for `strong` and enough for `word`.
    pub factor: Option<FactorRecord>,
    /// Why an orchestrator approves it in its own name; `word` needs this or a factor.
    pub reason: Option<String>,
}

/// Why the kernel refused an approval.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KernelError {
    /// `strong` without a factor record.
    #[error("a `strong` verdict needs an owner factor record")]
    MissingFactor,
    /// `word` with neither a reason nor a factor.
    #[error("a `word` verdict needs an orchestrator's reason or an owner factor")]
    MissingReason,
    /// `deny` is never approvable.
    #[error("a denied capability cannot be approved")]
    Denied,
}

/// A kernel decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The final verdict.
    pub verdict: Verdict,
    /// The canonical capability, when it parsed.
    pub capability: Option<String>,
    /// The floor from the rule layers.
    pub floor: Option<Verdict>,
    /// The labels the capability carries, sorted.
    pub labels: Vec<String>,
    /// Why, for denials.
    pub reason: Option<String>,
    /// The plugin behind it, for a capability that is not cylinder's own. The kernel does not know
    /// it; [`crate::scope::Decider`] adds it.
    pub plugin: Option<Offered>,
}

impl Decision {
    fn deny(reason: String) -> Self {
        Self {
            verdict: Verdict::Deny,
            capability: None,
            floor: None,
            labels: Vec::new(),
            reason: Some(reason),
            plugin: None,
        }
    }

    /// The stricter of two decisions about the same capability, with the labels of both.
    #[must_use]
    pub fn stricter(self, other: Self) -> Self {
        let labels: BTreeSet<String> = self.labels.iter().chain(&other.labels).cloned().collect();
        let floor = match (self.floor, other.floor) {
            (Some(a), Some(b)) => Some(a.stricter(b)),
            (a, b) => a.or(b),
        };
        let strictest = if other.verdict > self.verdict {
            other
        } else {
            self
        };
        Self {
            floor,
            labels: labels.into_iter().collect(),
            ..strictest
        }
    }
}

/// The three rule layers.
#[derive(Debug, Clone, Default)]
pub struct Layers {
    /// Built-in defaults.
    pub builtin: RuleSet,
    /// The owner's rules and labels.
    pub owner: RuleSet,
    /// The project's current and accepted rules, if the decision is made for a project.
    pub project: Option<ProjectLayer>,
}

/// The floor for one capability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Floor {
    /// The verdict.
    pub verdict: Verdict,
    /// The labels the capability carries, sorted (current and accepted labels together).
    pub labels: Vec<String>,
    /// Why, when the project layer forces a denial.
    pub reason: Option<String>,
}

impl Layers {
    /// The floor verdict for a canonical capability string.
    #[must_use]
    pub fn floor(&self, capability: &str) -> Verdict {
        self.resolve(capability).verdict
    }

    /// The floor verdict, labels and denial reason for a canonical capability string.
    #[must_use]
    pub fn resolve(&self, capability: &str) -> Floor {
        let base = project::Base {
            builtin: &self.builtin,
            owner: &self.owner,
            fallback: FALLBACK,
        };
        let parsed = Capability::parse(capability).ok();
        let floor = |e: project::Eval| Floor {
            verdict: e.verdict,
            labels: e.labels.into_iter().collect(),
            reason: None,
        };
        let Some(layer) = &self.project else {
            return floor(base.plain(capability));
        };
        let candidate = match &layer.candidate {
            Ok(c) => c,
            Err(e) => {
                return Floor {
                    verdict: Verdict::Deny,
                    labels: base.plain(capability).labels.into_iter().collect(),
                    reason: Some(format!("project `{}` policy is unusable: {e}", layer.name)),
                };
            }
        };
        match &layer.accepted {
            Some(a) if a.hash == candidate.hash => {
                floor(base.eval(layer, candidate, capability, parsed.as_ref(), true))
            }
            Some(a) => {
                let current = base.eval(layer, candidate, capability, parsed.as_ref(), false);
                let accepted = base.eval(layer, a, capability, parsed.as_ref(), true);
                let labels: BTreeSet<String> =
                    current.labels.union(&accepted.labels).cloned().collect();
                Floor {
                    verdict: current.verdict.stricter(accepted.verdict),
                    labels: labels.into_iter().collect(),
                    reason: None,
                }
            }
            None => floor(base.eval(layer, candidate, capability, parsed.as_ref(), false)),
        }
    }
}

/// The kernel.
#[derive(Debug, Clone)]
pub struct Kernel {
    config: KernelConfig,
    layers: Layers,
}

impl Kernel {
    /// A kernel with the owner's `[kernel]` config and the rule layers.
    #[must_use]
    pub fn new(config: KernelConfig, layers: Layers) -> Self {
        Self { config, layers }
    }

    /// The same kernel deciding for a project.
    #[must_use]
    pub fn with_project(mut self, project: ProjectLayer) -> Self {
        self.layers.project = Some(project);
        self
    }

    /// The rule layers.
    #[must_use]
    pub fn layers(&self) -> &Layers {
        &self.layers
    }

    /// The floor for a capability string, after parsing and the allowlist.
    ///
    /// # Errors
    ///
    /// The reason the capability is denied before policy runs.
    pub fn floor(&self, capability: &str) -> Result<(Capability, Verdict), String> {
        self.resolve(capability).map(|(c, f)| (c, f.verdict))
    }

    fn resolve(&self, capability: &str) -> Result<(Capability, Floor), String> {
        let capability = Capability::parse(capability).map_err(|e| e.to_string())?;
        if let Some(allowed) = self.config.accounts.get(capability.provider())
            && !allowed
                .iter()
                .any(|a| a.eq_ignore_ascii_case(capability.account()))
        {
            return Err(format!(
                "account `{}` is not in the `{}` allowlist",
                capability.account(),
                capability.provider()
            ));
        }
        let floor = self.layers.resolve(&capability.to_string());
        Ok((capability, floor))
    }

    /// Decides a capability by the rules.
    #[must_use]
    pub fn decide(&self, capability: &str) -> Decision {
        match self.resolve(capability) {
            Ok((capability, floor)) => Decision {
                verdict: floor.verdict,
                capability: Some(capability.to_string()),
                floor: Some(floor.verdict),
                labels: floor.labels,
                reason: floor.reason,
                plugin: None,
            },
            Err(reason) => Decision::deny(reason),
        }
    }

    /// Checks that an approval is enough for `verdict`.
    ///
    /// # Errors
    ///
    /// The missing piece, or [`KernelError::Denied`].
    pub fn check_approval(verdict: Verdict, approval: &Approval) -> Result<(), KernelError> {
        match verdict {
            Verdict::Auto => Ok(()),
            Verdict::Word
                if approval.factor.is_some()
                    || approval
                        .reason
                        .as_deref()
                        .is_some_and(|r| !r.trim().is_empty()) =>
            {
                Ok(())
            }
            Verdict::Word => Err(KernelError::MissingReason),
            Verdict::Strong if approval.factor.is_some() => Ok(()),
            Verdict::Strong => Err(KernelError::MissingFactor),
            Verdict::Deny => Err(KernelError::Denied),
        }
    }
}
