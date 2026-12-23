//! Rule layers: built-in, owner and project.
//!
//! A rule file (`policy.toml`) is TOML:
//!
//! ```toml
//! [[rule]]
//! capability = "github:*#contents=write"   # `*` matches any run of characters
//! verdict = "auto"
//! locked = false                            # built-in rules: a broad owner rule does not loosen it
//! labels = ["env=prod"]                     # optional: the capability must carry every label
//! requester = "job"                         # optional: only for this requester role
//! ```
//!
//! Labels are attached to capabilities by `[[label]]` entries in `cylinder.toml`:
//!
//! ```toml
//! [[label]]
//! capability = "deploy:acme/shop/*"
//! labels = ["env=prod"]
//! ```

use std::collections::BTreeSet;

use cylinder_core::{ConfigError, ConfigSet};
use serde::{Deserialize, Deserializer, Serialize};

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

/// Whether `label` has the form `key=value` (`[a-z0-9-]+=[a-z0-9._-]+`).
#[must_use]
pub fn valid_label(label: &str) -> bool {
    label.split_once('=').is_some_and(|(key, value)| {
        !key.is_empty()
            && !value.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && value.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            })
    })
}

fn labels<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let labels = Vec::<String>::deserialize(d)?;
    if let Some(bad) = labels.iter().find(|l| !valid_label(l)) {
        return Err(serde::de::Error::custom(format!(
            "label `{bad}` must have the form key=value ([a-z0-9-]+=[a-z0-9._-]+)"
        )));
    }
    Ok(labels)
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
    /// Labels the capability must carry for the rule to match.
    #[serde(default, deserialize_with = "labels")]
    pub labels: Vec<String>,
    /// The requester role this rule applies to; `None` applies to both.
    #[serde(default)]
    pub requester: Option<Requester>,
}

impl Rule {
    /// An unlocked rule without labels.
    #[must_use]
    pub fn new(capability: &str, verdict: Verdict) -> Self {
        Self {
            capability: capability.to_owned(),
            verdict,
            locked: false,
            labels: Vec::new(),
            requester: None,
        }
    }

    /// The same rule, locked.
    #[must_use]
    pub fn locked(mut self) -> Self {
        self.locked = true;
        self
    }

    /// The same rule, matching only capabilities carrying every one of `labels`.
    #[must_use]
    pub fn with_labels(mut self, labels: &[&str]) -> Self {
        self.labels = labels.iter().map(|l| (*l).to_owned()).collect();
        self
    }

    fn applies(&self, capability: &str, labels: &BTreeSet<String>) -> bool {
        matches(&self.capability, capability) && self.labels.iter().all(|l| labels.contains(l))
    }
}

/// Attaches labels to every capability its pattern matches.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelRule {
    /// A capability pattern; `*` matches any run of characters.
    pub capability: String,
    /// The labels, each `key=value`.
    #[serde(deserialize_with = "labels")]
    pub labels: Vec<String>,
}

impl LabelRule {
    /// Labels `capability` with `labels`.
    #[must_use]
    pub fn new(capability: &str, labels: &[&str]) -> Self {
        Self {
            capability: capability.to_owned(),
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleFile {
    #[serde(default)]
    rule: Vec<Rule>,
}

/// The rules and labels of one layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleSet {
    /// The rules, in file order.
    pub rules: Vec<Rule>,
    /// The label entries, in file order.
    pub labels: Vec<LabelRule>,
}

/// The part of a capability string that is compared without regard to case: the resource, except
/// what follows the project in a `secret:` resource. GitHub does not tell names apart by case; git
/// does so for files, and sops for keys.
fn caseless(capability: &str) -> std::ops::Range<usize> {
    let Some(start) = capability.find(':').map(|i| i + 1) else {
        return 0..0;
    };
    let end = capability.rfind('#').unwrap_or(capability.len()).max(start);
    if !capability.starts_with("secret:") {
        return start..end;
    }
    let project = capability[start..end]
        .match_indices('/')
        .nth(1)
        .map_or(end, |(i, _)| start + i);
    start..project
}

/// `pattern` with the repository it names spelled as in a canonical capability.
fn canonical(pattern: &str) -> std::borrow::Cow<'_, str> {
    if let Some((head, access)) = pattern.rsplit_once('#')
        && (head.starts_with("github:") || head.starts_with("policy:"))
        && !head.ends_with('*')
    {
        let name = super::capability::without_git(head.trim_end_matches('/'));
        // `*.git` names no repository: leave it as it is rather than match everything.
        if name.len() < head.len() && !name.ends_with(['*', '/', ':']) {
            return format!("{name}#{access}").into();
        }
    }
    pattern.into()
}

/// Whether `pattern` matches a canonical capability string; `*` matches any run of characters.
/// Names are compared as their owner compares them: a resource without regard to case, except the
/// file and key of a secret.
#[must_use]
pub fn matches(pattern: &str, capability: &str) -> bool {
    let pattern = canonical(pattern);
    let (s, fold) = (capability.as_bytes(), caseless(capability));
    let at = |part: &[u8], from: usize| {
        s.get(from..from + part.len()).is_some_and(|found| {
            found.iter().zip(part).enumerate().all(|(i, (a, b))| {
                a == b || (fold.contains(&(from + i)) && a.eq_ignore_ascii_case(b))
            })
        })
    };
    let parts: Vec<&[u8]> = pattern.split('*').map(str::as_bytes).collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if parts.len() == 1 {
        return first.len() == s.len() && at(first, 0);
    }
    if s.len() < first.len() + last.len() || !at(first, 0) || !at(last, s.len() - last.len()) {
        return false;
    }
    let (mut from, end) = (first.len(), s.len() - last.len());
    for part in &parts[1..parts.len() - 1] {
        let found = (from..=end.saturating_sub(part.len())).find(|i| at(part, *i));
        match found {
            Some(i) if i + part.len() <= end => from = i + part.len(),
            _ => return false,
        }
    }
    true
}

/// [`matches`] for a pattern of resources alone.
#[must_use]
pub fn matches_resource(pattern: &str, capability: &super::Capability) -> bool {
    let provider = capability.provider();
    matches(
        &format!("{provider}:{pattern}#"),
        &format!("{provider}:{}#", capability.resource()),
    )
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
        Ok(Self::of(parsed.rule))
    }

    /// Rules from a list, without labels.
    #[must_use]
    pub fn of(rules: Vec<Rule>) -> Self {
        Self {
            rules,
            labels: Vec::new(),
        }
    }

    /// The same set with `labels` added.
    #[must_use]
    pub fn with_labels(mut self, labels: Vec<LabelRule>) -> Self {
        self.labels.extend(labels);
        self
    }

    /// The rules that apply to `role`, with every label entry.
    #[must_use]
    pub fn for_role(&self, role: Requester) -> Self {
        Self {
            rules: self
                .rules
                .iter()
                .filter(|r| r.requester.is_none_or(|q| q == role))
                .cloned()
                .collect(),
            labels: self.labels.clone(),
        }
    }

    /// The labels this layer attaches to `capability`.
    #[must_use]
    pub fn labels_for(&self, capability: &str) -> BTreeSet<String> {
        self.labels
            .iter()
            .filter(|l| matches(&l.capability, capability))
            .flat_map(|l| l.labels.iter().cloned())
            .collect()
    }

    /// The best rule matching a capability without labels.
    #[must_use]
    pub fn best(&self, capability: &str) -> Option<&Rule> {
        self.best_with(capability, &BTreeSet::new())
    }

    /// The best rule matching a capability carrying `labels`: the one requiring the most labels,
    /// then the most specific (most literal characters), then the stricter one.
    #[must_use]
    pub fn best_with(&self, capability: &str, labels: &BTreeSet<String>) -> Option<&Rule> {
        self.matching(capability, labels)
            .into_iter()
            .max_by_key(|r| {
                (
                    r.labels.len(),
                    r.capability.chars().filter(|c| *c != '*').count(),
                    r.verdict,
                )
            })
    }

    /// Every rule matching a capability carrying `labels`, in file order.
    #[must_use]
    pub fn matching(&self, capability: &str, labels: &BTreeSet<String>) -> Vec<&Rule> {
        self.rules
            .iter()
            .filter(|r| r.applies(capability, labels))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_in_any_case() {
        for (pattern, capability) in [
            ("github:Acme/Lib#*", "github:acme/lib#contents=write"),
            ("github:acme/L*#*=write", "github:acme/lib#contents=write"),
            ("github:*/LIB#contents=*", "github:acme/lib#contents=write"),
            ("github:acme/lib.git#*", "github:acme/lib#contents=write"),
            ("github:acme/lib/#*", "github:acme/lib#contents=write"),
            ("deploy:acme/Shop/*", "deploy:acme/shop/web#run"),
            (
                "secret:Acme/Ops/agent/key#read",
                "secret:acme/ops/agent/key#read",
            ),
            (
                "secret:*/Ops/agent/*#read",
                "secret:Acme/ops/agent/KEY#read",
            ),
            ("*", "github:acme/lib#contents=write"),
        ] {
            assert!(matches(pattern, capability), "{pattern} {capability}");
        }
    }

    #[test]
    fn what_differs_does_not_match() {
        for (pattern, capability) in [
            ("github:acme/lib#*", "github:acme/lib2#contents=write"),
            ("github:acme/lib#*", "github:acme/li#contents=write"),
            ("GitHub:acme/lib#*", "github:acme/lib#contents=write"),
            (
                "github:acme/*#Contents=write",
                "github:acme/lib#contents=write",
            ),
            // Not a name: it must not turn into `github:*#*`.
            ("github:*.git#*", "github:acme/lib#contents=write"),
            // Files and keys of a secret are told apart by case.
            (
                "secret:acme/ops/agent/key#read",
                "secret:acme/ops/agent/KEY#read",
            ),
            (
                "secret:acme/ops/Agent/*#read",
                "secret:acme/ops/agent/key#read",
            ),
            ("aXbXa*aXa", "aXbXa"),
            ("ab*ab", "ab"),
            ("*a*a*", "a"),
        ] {
            assert!(!matches(pattern, capability), "{pattern} {capability}");
        }
    }

    #[test]
    fn a_resource_pattern_follows_the_same_rules() {
        let c = |s: &str| super::super::Capability::parse(s).unwrap();
        assert!(matches_resource(
            "Acme/Shop-*",
            &c("deploy:acme/shop-web#run")
        ));
        assert!(matches_resource("*", &c("github:acme/app#contents=read")));
        assert!(!matches_resource(
            "acme/ops/Agent/*",
            &c("secret:acme/ops/agent/k#read")
        ));
    }
}
