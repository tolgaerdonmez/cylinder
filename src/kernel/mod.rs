//! The kernel: rules that hold whatever plugins are installed.
//!
//! - A capability is parsed before any plugin sees it; an unparsable one is denied.
//! - The account allowlist (`[kernel.accounts]`) denies resources of unlisted accounts.
//! - The floor verdict comes from the rule layers (built-in → owner → project, see [`project`]
//!   for how project content can only tighten); the `policy` service and
//!   `policy/decide` listeners run with the floor as the innermost default, and the final verdict
//!   is the stricter of the floor and their answer. Plugins can tighten, never loosen.
//! - Approving `strong` needs a factor record; approving `word` needs an orchestrator's
//!   recorded reason or a factor record.
//! - The `policy` and `approvals` services can only be provided by the owner-designated plugin,
//!   unless the owner config sets `[kernel] allow_policy_replacement = true` and a `strong` factor
//!   record backs the replacement.
//!
//! The kernel is host code wrapping dispatch, not a listener, so no `prepend` can pre-empt it.

pub mod builtin;
pub mod capability;
pub mod project;
pub mod prompt;
pub mod rules;
pub mod verdict;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use cylinder_core::{BoxError, Ctx, Event, Runtime, Service, mode};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

pub use capability::{Capability, CapabilityError};
pub use project::{ProjectLayer, ProjectRules, ProjectState};
pub use rules::{LabelRule, Requester, Rule, RuleSet};
pub use verdict::Verdict;

/// The verdict for a capability no rule matches. Fail safe until the default tables (V2) land.
pub const FALLBACK: Verdict = Verdict::Strong;

/// The services only the owner-designated plugin may provide.
pub const GUARDED_SERVICES: [&str; 2] = ["policy", "approvals"];

fn default_policy_provider() -> String {
    "policy-layers".to_owned()
}

fn default_approvals_provider() -> String {
    "approvals".to_owned()
}

/// The `[kernel]` section of the owner config.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KernelConfig {
    /// Allows a plugin other than the designated one to provide `policy` or `approvals`.
    #[serde(default)]
    pub allow_policy_replacement: bool,
    /// Allowed accounts per provider; a provider listed here denies every other account.
    #[serde(default)]
    pub accounts: BTreeMap<String, Vec<String>>,
    /// The plugin that provides `policy`.
    #[serde(default = "default_policy_provider")]
    pub policy_provider: String,
    /// The plugin that provides `approvals`.
    #[serde(default = "default_approvals_provider")]
    pub approvals_provider: String,
}

impl Default for KernelConfig {
    fn default() -> Self {
        Self {
            allow_policy_replacement: false,
            accounts: BTreeMap::new(),
            policy_provider: default_policy_provider(),
            approvals_provider: default_approvals_provider(),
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

/// The owner's `strong` approval of a replacement `policy` or `approvals` provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacementApproval {
    /// `policy` or `approvals`.
    pub service: String,
    /// The replacing plugin.
    pub plugin: String,
    /// The factor that approved it.
    pub factor: FactorRecord,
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

/// What `policy/decide` listeners and the `policy` service receive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecideArgs {
    /// The parsed capability.
    pub capability: Capability,
    /// The kernel's floor verdict.
    pub floor: Verdict,
    /// The labels the capability carries, sorted.
    pub labels: Vec<String>,
}

/// The policy decision event: around-middleware returning a verdict.
pub struct PolicyDecide;

impl Event for PolicyDecide {
    const NAME: &'static str = "policy/decide";
    type Args = DecideArgs;
    type Out = Verdict;
    type Mode = mode::Waterfall;
}

/// The `policy` service. Its answer is raised to the kernel's floor.
pub trait Policy: Send + Sync {
    /// Decides a capability.
    fn decide(&self, args: DecideArgs) -> BoxFuture<'static, Result<Verdict, BoxError>>;
}

impl Service for dyn Policy {
    const NAME: &'static str = "policy";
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
}

impl Decision {
    fn deny(reason: String) -> Self {
        Self {
            verdict: Verdict::Deny,
            capability: None,
            floor: None,
            labels: Vec::new(),
            reason: Some(reason),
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

    /// Installs the replacement guard on `runtime`. Call before any plugin loads.
    pub fn install(&self, runtime: &Runtime, approvals: Vec<ReplacementApproval>) {
        let config = self.config.clone();
        runtime.guard_provide(Arc::new(move |req| {
            let designated = match req.name.as_str() {
                "policy" => &config.policy_provider,
                "approvals" => &config.approvals_provider,
                _ => return Ok(()),
            };
            if req.plugin == *designated {
                return Ok(());
            }
            if !config.allow_policy_replacement {
                return Err(format!(
                    "kernel: only `{designated}` may provide `{}` unless the owner config sets \
                     `[kernel] allow_policy_replacement = true`",
                    req.name
                ));
            }
            if approvals
                .iter()
                .any(|a| a.service == req.name && a.plugin == req.plugin)
            {
                Ok(())
            } else {
                Err(format!(
                    "kernel: replacing `{}` with `{}` needs a `strong` factor record",
                    req.name, req.plugin
                ))
            }
        }));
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

    /// Decides a capability. Plugins may only make the verdict stricter; any error denies.
    pub async fn decide(&self, ctx: &Ctx, capability: &str) -> Decision {
        let (capability, resolved) = match self.resolve(capability) {
            Ok(v) => v,
            Err(reason) => return Decision::deny(reason),
        };
        let canonical = capability.to_string();
        let floor = resolved.verdict;
        let labels = resolved.labels;
        if let Some(reason) = resolved.reason {
            return Decision {
                verdict: Verdict::Deny,
                capability: Some(canonical),
                floor: Some(floor),
                labels,
                reason: Some(reason),
            };
        }
        let args = DecideArgs {
            capability,
            floor,
            labels: labels.clone(),
        };
        let answer = match ctx.service::<dyn Policy>() {
            Some(policy) => policy.decide(args).await.map_err(|e| e.to_string()),
            None => ctx
                .waterfall::<PolicyDecide, _, _>(args, |a| async move { Ok(a.floor) })
                .await
                .map_err(|e| e.to_string()),
        };
        match answer {
            Ok(verdict) => Decision {
                verdict: floor.stricter(verdict),
                capability: Some(canonical),
                floor: Some(floor),
                labels,
                reason: None,
            },
            Err(reason) => Decision {
                verdict: Verdict::Deny,
                capability: Some(canonical),
                floor: Some(floor),
                labels,
                reason: Some(format!("policy failed: {reason}")),
            },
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

/// The default `policy` provider: dispatches `policy/decide` with the floor as the inner default.
pub struct PolicyLayers {
    ctx: Ctx,
}

impl PolicyLayers {
    /// The provider, dispatching through `ctx`.
    #[must_use]
    pub fn new(ctx: Ctx) -> Self {
        Self { ctx }
    }
}

impl Policy for PolicyLayers {
    fn decide(&self, args: DecideArgs) -> BoxFuture<'static, Result<Verdict, BoxError>> {
        let ctx = self.ctx.clone();
        Box::pin(async move {
            Ok(ctx
                .waterfall::<PolicyDecide, _, _>(args, |a| async move { Ok(a.floor) })
                .await?)
        })
    }
}
