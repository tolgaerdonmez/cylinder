//! Approval prompts: what the owner reads before saying yes.
//!
//! The order is fixed: the verdict needed, the canonical capability set, cylinder's own risk
//! summary, and only then - on one line, labelled `requester says:` - the reason the requester
//! supplied. The reason is agent text, so it is flattened to one line and quoted: it cannot
//! forge a capability line or a risk line.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::Serialize;

use super::project::ProjectState;
use super::{Capability, Decision, Verdict};

/// The longest requester reason shown, in characters.
pub const MAX_REASON: usize = 200;

/// One capability in a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PromptItem {
    /// The canonical capability.
    pub capability: String,
    /// Its verdict.
    pub verdict: Verdict,
    /// Its labels, sorted.
    pub labels: Vec<String>,
}

/// An approval prompt. Serializes with its fields in display order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prompt {
    /// The strictest verdict among the capabilities: what approving needs.
    pub verdict: Verdict,
    /// The canonical capabilities, deduplicated and sorted.
    pub capabilities: Vec<PromptItem>,
    /// Cylinder's risk summary.
    pub risk: Vec<String>,
    /// The requester's reason, sanitized; always last.
    pub requester_says: Option<String>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Access {
    Admin,
    Write,
    Read,
}

fn access(capability: &str) -> Access {
    let access = Capability::parse(capability)
        .map(|c| c.access().to_owned())
        .unwrap_or_default();
    if access.contains("admin") {
        Access::Admin
    } else if access == "write"
        || access.ends_with("=write")
        || matches!(access.as_str(), "run" | "delete" | "push" | "deploy")
    {
        Access::Write
    } else {
        Access::Read
    }
}

/// Flattens agent text to one quoted line of at most [`MAX_REASON`] characters.
#[must_use]
pub fn sanitize(reason: &str) -> String {
    let flat: String = reason
        .chars()
        .map(|c| {
            let invisible = matches!(c,
                '\u{2028}' | '\u{2029}' | '\u{200e}' | '\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            if c.is_control() || invisible { ' ' } else { c }
        })
        .collect();
    let mut shown: String = flat.trim().chars().take(MAX_REASON).collect();
    if flat.trim().chars().count() > MAX_REASON {
        shown.push('…');
    }
    serde_json::to_string(&shown).unwrap_or_default()
}

impl Prompt {
    /// A prompt for `decisions` made for `project` (name and state), with the requester's
    /// `reason`. Decisions whose capability did not parse are left out: they are denied.
    #[must_use]
    pub fn new(
        decisions: &[Decision],
        project: Option<(&str, ProjectState)>,
        reason: Option<&str>,
    ) -> Self {
        let mut items: BTreeMap<String, PromptItem> = BTreeMap::new();
        for d in decisions {
            if let Some(capability) = &d.capability {
                let item = items
                    .entry(capability.clone())
                    .or_insert_with(|| PromptItem {
                        capability: capability.clone(),
                        verdict: d.verdict,
                        labels: Vec::new(),
                    });
                item.verdict = item.verdict.stricter(d.verdict);
                let labels: BTreeSet<String> =
                    item.labels.iter().chain(&d.labels).cloned().collect();
                item.labels = labels.into_iter().collect();
            }
        }
        let capabilities: Vec<PromptItem> = items.into_values().collect();
        let verdict = capabilities
            .iter()
            .map(|i| i.verdict)
            .max()
            .unwrap_or(Verdict::Deny);
        let mut risk = Vec::new();
        let mut by_label: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for item in &capabilities {
            for label in &item.labels {
                by_label.entry(label).or_default().push(&item.capability);
            }
        }
        for (label, caps) in by_label {
            risk.push(format!("labelled {label}: {}", caps.join(", ")));
        }
        for (kind, name) in [(Access::Admin, "admin"), (Access::Write, "write")] {
            let caps: Vec<&str> = capabilities
                .iter()
                .filter(|i| access(&i.capability) == kind)
                .map(|i| i.capability.as_str())
                .collect();
            if !caps.is_empty() {
                risk.push(format!("{name} access: {}", caps.join(", ")));
            }
        }
        let denied: Vec<&str> = capabilities
            .iter()
            .filter(|i| i.verdict == Verdict::Deny)
            .map(|i| i.capability.as_str())
            .collect();
        if !denied.is_empty() {
            risk.push(format!("denied: {}", denied.join(", ")));
        }
        match project {
            Some((name, ProjectState::AwaitingAcceptance)) => risk.push(format!(
                "project {name}: policy change awaiting acceptance; verdicts use the stricter of \
                 the current and the accepted policy"
            )),
            Some((name, ProjectState::Malformed | ProjectState::Unresolved)) => risk.push(format!(
                "project {name}: policy unusable; every capability is denied"
            )),
            _ => {}
        }
        if risk.is_empty() {
            risk.push("no labels, write or admin access found".to_owned());
        }
        Self {
            verdict,
            capabilities,
            risk,
            requester_says: reason.map(sanitize),
        }
    }

    /// The prompt as text, in display order.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = format!("approval needed: {}\ncapabilities:\n", self.verdict);
        for item in &self.capabilities {
            let _ = write!(out, "  {}  {}", item.capability, item.verdict);
            if !item.labels.is_empty() {
                let _ = write!(out, "  [{}]", item.labels.join(", "));
            }
            out.push('\n');
        }
        out.push_str("risk:\n");
        for line in &self.risk {
            let _ = writeln!(out, "  - {line}");
        }
        if let Some(reason) = &self.requester_says {
            let _ = writeln!(out, "requester says: {reason}");
        }
        out
    }
}
