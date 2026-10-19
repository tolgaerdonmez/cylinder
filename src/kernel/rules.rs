//! Rule layers: built-in, owner and project.
//!
//! A rule file is TOML:
//!
//! ```toml
//! [[rule]]
//! capability = "github:*#contents=write"   # `*` matches any run of characters
//! verdict = "auto"
//! locked = false                            # owner rules only: projects may not loosen it
//! requester = "job"                         # optional: only for this requester role
//! ```

use cylinder_core::{ConfigError, ConfigSet};
use serde::{Deserialize, Serialize};

use super::verdict::Verdict;

/// Who asks for a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Requester {
    /// The orchestrator (no job lease).
    Orchestrator,
    /// A job, identified by its grant's lease.
    Job,
}

impl std::fmt::Display for Requester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Orchestrator => "orchestrator",
            Self::Job => "job",
        })
    }
}

/// One rule.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// A capability pattern; `*` matches any run of characters.
    pub capability: String,
    /// The verdict for matching capabilities.
    pub verdict: Verdict,
    /// Whether later layers may not loosen it.
    #[serde(default)]
    pub locked: bool,
    /// The requester role this rule applies to; `None` applies to both.
    #[serde(default)]
    pub requester: Option<Requester>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleFile {
    #[serde(default)]
    rule: Vec<Rule>,
}

/// The rules of one layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleSet {
    /// The rules, in file order.
    pub rules: Vec<Rule>,
    /// Whether the owner accepted this exact content (project layer only).
    pub accepted: bool,
}

fn matches(pattern: &str, s: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == s;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !s.starts_with(first) || !s[first.len()..].ends_with(last) {
        return false;
    }
    let mut rest = &s[first.len()..s.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    true
}

impl RuleSet {
    /// Parses a rule file.
    ///
    /// # Errors
    ///
    /// A syntax or validation error located by file and line.
    pub fn from_toml(file: &str, text: &str) -> Result<Self, ConfigError> {
        let set = ConfigSet::from_sources(&[(file, text)])?;
        let parsed: RuleFile = set.get("")?;
        Ok(Self {
            rules: parsed.rule,
            accepted: false,
        })
    }

    /// Rules from a list.
    #[must_use]
    pub fn of(rules: Vec<Rule>) -> Self {
        Self {
            rules,
            accepted: false,
        }
    }

    /// The rules that apply to `role`.
    #[must_use]
    pub fn for_role(&self, role: Requester) -> Self {
        Self {
            rules: self
                .rules
                .iter()
                .filter(|r| r.requester.is_none_or(|q| q == role))
                .cloned()
                .collect(),
            accepted: self.accepted,
        }
    }

    /// The most specific matching rule (most literal characters); ties go to the stricter one.
    #[must_use]
    pub fn best(&self, capability: &str) -> Option<&Rule> {
        self.rules
            .iter()
            .filter(|r| matches(&r.capability, capability))
            .max_by_key(|r| {
                (
                    r.capability.chars().filter(|c| *c != '*').count(),
                    r.verdict,
                )
            })
    }
}
