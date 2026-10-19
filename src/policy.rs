//! Built-in policy tables per requester role (requirements P-2) and grant-level escalation.
//!
//! Rules match canonical capability strings `provider:resource#access` with `*` wildcards; the
//! most specific match wins within a layer (see [`crate::kernel::RuleSet::best`]). Anything no
//! rule matches gets the kernel fallback, `strong`.

use crate::kernel::{Capability, Layers, Requester, Rule, RuleSet, Verdict};

fn rules(table: &[(&str, Verdict)]) -> RuleSet {
    RuleSet::of(
        table
            .iter()
            .map(|(capability, verdict)| Rule {
                capability: (*capability).to_owned(),
                verdict: *verdict,
                locked: false,
                requester: None,
            })
            .collect(),
    )
}

/// The built-in rules for the orchestrator.
#[must_use]
pub fn orchestrator() -> RuleSet {
    use Verdict::{Auto, Deny, Strong, Word};
    rules(&[
        // Reads.
        ("github:*#*=read", Auto),
        ("github:*#metadata=read", Auto),
        // Writes to the worker's own repositories (more than one repository escalates, below).
        ("github:*#contents=write", Auto),
        ("github:*#pull-requests=write", Auto),
        ("github:*#issues=write", Auto),
        ("github:*#workflows=write", Word),
        ("github:*#resume", Strong),
        ("github:*#administration=*", Deny),
        ("k8s:*#view", Auto),
        ("k8s:*#cluster-admin", Strong),
        ("secret:agent/*#read", Auto),
        ("secret:*#read", Word),
        ("deploy:*#*", Strong),
        ("hetzner:*#write", Strong),
        ("money:*#*", Strong),
        ("plugin:*#install", Strong),
        ("plugin:*#upgrade", Strong),
        ("policy:*#accept", Strong),
        ("*#delete", Strong),
    ])
}

/// The built-in rules for a job asking for more (escalation): reads need the owner's word,
/// writes an owner factor, administration never.
#[must_use]
pub fn job() -> RuleSet {
    use Verdict::{Deny, Strong, Word};
    rules(&[
        ("github:*#*=read", Word),
        ("github:*#*=write", Strong),
        ("github:*#administration=*", Deny),
    ])
}

/// The rule layers for `role`: the built-in table and the owner's rules that apply to it.
#[must_use]
pub fn layers(role: Requester, owner: &RuleSet) -> Layers {
    Layers {
        builtin: match role {
            Requester::Orchestrator => orchestrator(),
            Requester::Job => job(),
        },
        owner: owner.for_role(role),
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
