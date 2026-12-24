//! Approval prompts: what the owner reads before saying yes.
//!
//! The order is fixed: the verdict needed, the canonical capability set, cylinder's own risk
//! summary, and only then - on one line, labelled `requester says:` - the reason the requester
//! supplied. The reason is agent text, so it is flattened to one line and quoted: it cannot
//! forge a capability line or a risk line. A grant's request carries an [`Explanation`] instead:
//! what the requester wants to do and why, treated the same way.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use cylinder_approval::WordsOf;
use serde::{Deserialize, Serialize, Serializer};

use super::project::ProjectState;
use super::{Capability, Decision, Verdict};
use crate::plugins::guards::Note;
use crate::plugins::kinds::Offered;

/// The longest requester reason shown, in characters.
pub const MAX_REASON: usize = 200;
/// The longest `what` of an explanation, in characters.
pub const MAX_WHAT: usize = 160;
/// The longest `why` of an explanation, in characters.
pub const MAX_WHY: usize = 400;

/// How far a capability reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Reads.
    Read,
    /// Changes things.
    Write,
    /// Administers things.
    Admin,
}

impl Access {
    /// The access of a canonical capability.
    #[must_use]
    pub fn of(capability: &str) -> Self {
        let access = Capability::parse(capability)
            .map(|c| c.access().to_owned())
            .unwrap_or_default();
        if access.contains("admin") {
            Self::Admin
        } else if matches!(access.as_str(), "read" | "view") || access.ends_with("=read") {
            Self::Read
        } else {
            // A role or verb cylinder does not know to be read only.
            Self::Write
        }
    }
}

/// How much attention a capability or a prompt deserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Read access the policy grants without asking.
    Normal,
    /// Write access, or a `word` verdict.
    Elevated,
    /// Admin access, or a `strong` (or denied) verdict.
    High,
}

impl Severity {
    fn of(access: Access, verdict: Verdict) -> Self {
        if access == Access::Admin || verdict >= Verdict::Strong {
            Self::High
        } else if access == Access::Write || verdict == Verdict::Word {
            Self::Elevated
        } else {
            Self::Normal
        }
    }
}

/// How a risk line is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Nothing to worry about.
    Info,
    /// Worth reading.
    Warn,
    /// Admin access, or something denied or unusable.
    Danger,
}

/// One line of cylinder's risk summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Risk {
    /// How it is shown.
    pub level: Level,
    /// The line.
    pub text: String,
}

impl Risk {
    fn new(level: Level, text: impl Into<String>) -> Self {
        Self {
            level,
            text: text.into(),
        }
    }
}

/// One capability in a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptItem {
    /// The canonical capability.
    pub capability: String,
    /// Its verdict.
    pub verdict: Verdict,
    /// Its labels, sorted.
    pub labels: Vec<String>,
    /// How far it reaches.
    pub access: Access,
    /// How much attention it deserves.
    pub severity: Severity,
    /// The capability in plain words (see [`plain`]).
    pub text: String,
    /// The plugin whose words `text` holds, behind `Plugin <name>:`. Absent for cylinder's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<WordsOf>,
}

impl PromptItem {
    /// `capability` as `d` has it, still without its labels and its severity.
    fn of(capability: &str, d: &Decision) -> Self {
        let offered = d.plugin.as_ref();
        Self {
            capability: capability.to_owned(),
            verdict: d.verdict,
            labels: Vec::new(),
            access: offered.map_or_else(|| Access::of(capability), |o| o.reach),
            severity: Severity::Normal,
            text: offered.map_or_else(|| plain(capability), |o| o.words.clone()),
            plugin: offered.map(Offered::words_of),
        }
    }
}

/// What cylinder says about the capabilities of plugins in `items`: whose they are, that it cannot
/// check them, and which of them the job keeps.
fn plugin_risk(items: &[PromptItem], kept: &BTreeSet<String>) -> Vec<Risk> {
    let mut by_plugin: BTreeMap<&WordsOf, Vec<&str>> = BTreeMap::new();
    for item in items {
        if let Some(plugin) = &item.plugin {
            by_plugin.entry(plugin).or_default().push(&item.capability);
        }
    }
    let mut risk = Vec::new();
    for (WordsOf { name, version }, all) in by_plugin {
        risk.push(Risk::new(
            Level::Warn,
            format!(
                "from the plugin {name} {version}; cylinder cannot check what it does: {}",
                all.join(", ")
            ),
        ));
        let kept: Vec<&str> = all.into_iter().filter(|c| kept.contains(*c)).collect();
        if !kept.is_empty() {
            risk.push(Risk::new(
                Level::Danger,
                format!(
                    "cannot be taken back: the job keeps what the plugin {name} hands it: {}",
                    kept.join(", ")
                ),
            ));
        }
    }
    risk
}

/// Why a requester asks, in its own words: agent text, one line each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Explanation {
    /// What it wants to do.
    pub what: String,
    /// Why it needs this access.
    pub why: String,
}

impl std::fmt::Display for Explanation {
    /// The last line of a terminal prompt, quoted so that it cannot pass for cylinder's own.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "requester says: {} - why: {}",
            quoted(&self.what),
            quoted(&self.why)
        )
    }
}

/// What a grant keeps of its prompt: the `prompt` object of the approval contract (4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPrompt {
    /// The highest severity among the capabilities.
    pub severity: Severity,
    /// The canonical capabilities, deduplicated and sorted.
    pub capabilities: Vec<PromptItem>,
    /// Cylinder's risk summary.
    pub risk: Vec<Risk>,
    /// What the requester says.
    pub explanation: Explanation,
}

fn risk_texts<S: Serializer>(risk: &[Risk], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(risk.iter().map(|r| &r.text))
}

/// An approval prompt. Serializes with its fields in display order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prompt {
    /// The strictest verdict among the capabilities: what approving needs.
    pub verdict: Verdict,
    /// The highest severity among the capabilities.
    pub severity: Severity,
    /// The canonical capabilities, deduplicated and sorted.
    pub capabilities: Vec<PromptItem>,
    /// Cylinder's risk summary; serialized as its lines only.
    #[serde(serialize_with = "risk_texts")]
    pub risk: Vec<Risk>,
    /// The requester's reason, sanitized; always last.
    pub requester_says: Option<String>,
}

/// What a GitHub permission allows, for a reader who does not know its name: the words for read
/// and for write, before the name of the repository or organization.
fn github_words(permission: &str) -> Option<(&'static str, &'static str)> {
    Some(match permission {
        "contents" => ("Read the code in", "Change code in"),
        "pull-requests" => ("Read pull requests in", "Open and change pull requests in"),
        "issues" => ("Read issues in", "Open and change issues in"),
        "metadata" => ("See basic information about", ""),
        "workflows" => ("", "Change the automation (GitHub Actions workflows) of"),
        "actions" => (
            "See automation runs (GitHub Actions) in",
            "Start, stop and delete automation runs (GitHub Actions) in",
        ),
        "checks" => ("See check results in", "Report check results in"),
        "statuses" => ("See commit statuses in", "Set commit statuses in"),
        "deployments" => ("See deployments of", "Create and change deployments of"),
        "administration" => (
            "Read the settings of",
            "Change the settings of, give people access to, or delete",
        ),
        "members" => (
            "See the members and teams of",
            "Add and remove members and teams of",
        ),
        "organization-self-hosted-runners" => (
            "See the machines that run automation for",
            "Add and remove the machines that run automation for",
        ),
        _ => return None,
    })
}

/// A canonical capability in plain words, for someone who does not know permission names; the
/// capability itself when cylinder has no words for it.
#[must_use]
pub fn plain(capability: &str) -> String {
    let words = Capability::parse(capability).ok().and_then(|c| {
        let resource = c.resource();
        match (c.provider(), c.access()) {
            ("github", access) => {
                let (permission, value) = access.split_once('=')?;
                let (read, write) = github_words(permission)?;
                let verb = match value {
                    "read" => read,
                    "write" => write,
                    _ => "",
                };
                let account = if resource.contains('/') {
                    ""
                } else {
                    "the organization "
                };
                (!verb.is_empty()).then(|| format!("{verb} {account}{resource}"))
            }
            ("secret", "read") => {
                let mut parts = resource.splitn(3, '/');
                let (owner, repo, path) = (parts.next()?, parts.next()?, parts.next()?);
                let (file, key) = path.rsplit_once('/')?;
                Some(format!(
                    "Read the secret \"{key}\" from the secret file \"{file}\" of {owner}/{repo}"
                ))
            }
            ("k8s", "view") => Some(format!(
                "Look at what runs in the Kubernetes cluster {resource}, without changing it"
            )),
            ("k8s", "cluster-admin") => Some(format!(
                "Do anything in the Kubernetes cluster {resource}, including deleting everything"
            )),
            ("k8s", role) => Some(format!(
                "Act in the Kubernetes cluster {resource} with the role \"{role}\""
            )),
            ("ssh-keys", "register") => Some(format!(
                "Add the SSH keys of the box {resource} to your GitHub account"
            )),
            _ => None,
        }
    });
    words.unwrap_or_else(|| capability.to_owned())
}

/// Flattens text to one line: line breaks and control characters become spaces, characters that
/// change the writing direction are dropped. Text in which nothing can be seen (white space and
/// zero-width characters only) becomes empty. What this returns is what a request may be signed
/// with, so limits count its characters (Unicode scalar values).
#[must_use]
pub fn one_line(text: &str) -> String {
    let flat: String = text
        .chars()
        .filter(|c| {
            !matches!(c,
                '\u{061c}' | '\u{200e}' | '\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let unseen = |c: char| {
        c.is_whitespace() || matches!(c, '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}')
    };
    if flat.chars().all(unseen) {
        return String::new();
    }
    flat.trim().to_owned()
}

/// Quotes one line, so that it cannot pass for a line of cylinder's own.
#[must_use]
pub fn quoted(line: &str) -> String {
    serde_json::to_string(line).unwrap_or_default()
}

/// Flattens agent text to one quoted line of at most [`MAX_REASON`] characters.
#[must_use]
pub fn sanitize(reason: &str) -> String {
    let flat = one_line(reason);
    let mut shown: String = flat.chars().take(MAX_REASON).collect();
    if flat.chars().count() > MAX_REASON {
        shown.push('…');
    }
    quoted(&shown)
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
        let mut kept = BTreeSet::new();
        for d in decisions {
            if let Some(o) = d.plugin.as_ref().filter(|o| !o.revocable) {
                kept.insert(o.capability.clone());
            }
            if let Some(capability) = &d.capability {
                let item = items
                    .entry(capability.clone())
                    .or_insert_with(|| PromptItem::of(capability, d));
                item.verdict = item.verdict.stricter(d.verdict);
                item.severity = Severity::of(item.access, item.verdict);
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
            risk.push(Risk::new(
                Level::Warn,
                format!("labelled {label}: {}", caps.join(", ")),
            ));
        }
        for (kind, name, level) in [
            (Access::Admin, "admin", Level::Danger),
            (Access::Write, "write", Level::Warn),
        ] {
            let caps: Vec<&str> = capabilities
                .iter()
                .filter(|i| i.access == kind)
                .map(|i| i.capability.as_str())
                .collect();
            if !caps.is_empty() {
                risk.push(Risk::new(
                    level,
                    format!("{name} access: {}", caps.join(", ")),
                ));
            }
        }
        risk.extend(plugin_risk(&capabilities, &kept));
        let denied: Vec<&str> = capabilities
            .iter()
            .filter(|i| i.verdict == Verdict::Deny)
            .map(|i| i.capability.as_str())
            .collect();
        if !denied.is_empty() {
            risk.push(Risk::new(
                Level::Danger,
                format!("denied: {}", denied.join(", ")),
            ));
        }
        match project {
            Some((name, ProjectState::AwaitingAcceptance)) => risk.push(Risk::new(
                Level::Warn,
                format!(
                    "project {name}: policy change awaiting acceptance; verdicts use the stricter \
                     of the current and the accepted policy"
                ),
            )),
            Some((name, ProjectState::Malformed | ProjectState::Unresolved)) => {
                risk.push(Risk::new(
                    Level::Danger,
                    format!("project {name}: policy unusable; every capability is denied"),
                ));
            }
            _ => {}
        }
        if risk.is_empty() {
            risk.push(Risk::new(
                Level::Info,
                "no labels, write or admin access found",
            ));
        }
        Self {
            verdict,
            severity: capabilities
                .iter()
                .map(|i| i.severity)
                .max()
                .unwrap_or(Severity::High),
            capabilities,
            risk,
            requester_says: reason.map(sanitize),
        }
    }

    /// The same prompt for a grant whose verdict is at least `verdict` because of `why`, a rule
    /// about the grant as a whole.
    #[must_use]
    pub fn escalated(mut self, verdict: Verdict, why: Option<&str>) -> Self {
        self.verdict = self.verdict.stricter(verdict);
        if let Some(why) = why {
            self.risk
                .push(Risk::new(Level::Warn, format!("escalated: {why}")));
        }
        self
    }

    /// The same prompt with what the guards of installed plugins did, one line each. The line is
    /// cylinder's; the plugin's reason stands in it in quotes, marked as what the plugin says.
    #[must_use]
    pub fn guarded(mut self, notes: &[Note]) -> Self {
        for line in notes.iter().flat_map(Note::lines) {
            self.risk.push(Risk::new(Level::Warn, one_line(&line)));
        }
        self
    }

    /// What a grant keeps of this prompt, with the requester's `explanation`.
    #[must_use]
    pub fn stored(self, explanation: Explanation) -> StoredPrompt {
        StoredPrompt {
            severity: self.severity,
            capabilities: self.capabilities,
            risk: self.risk,
            explanation,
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
            // cylinder's own capabilities say what they are; a plugin's need its words.
            if item.plugin.is_some() {
                let _ = writeln!(out, "    {}", item.text);
            }
        }
        out.push_str("risk:\n");
        for line in &self.risk {
            let _ = writeln!(out, "  - {}", line.text);
        }
        if let Some(reason) = &self.requester_says {
            let _ = writeln!(out, "requester says: {reason}");
        }
        out
    }
}
