//! The request body (contract 4.1).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::{is_blank, is_hex, is_id, is_plain_line};
use crate::{Body, Domain, Refusal, Scope};

/// What approving needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// An orchestrator or the owner decides.
    Word,
    /// An owner factor.
    Strong,
}

/// What a request asks for. Other names are reserved and refused as unsupported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A grant.
    Grant,
}

/// Who asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The orchestrator.
    Orchestrator,
    /// A job inside a grant.
    Job,
}

/// How the box settled the caller's role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ObservedVia {
    /// The caller presented its grant's lease.
    Lease,
    /// The caller is a listed orchestrator user.
    Orchestrator,
    /// The caller only claimed it; advisory.
    Env,
}

/// What the box itself saw of the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observed {
    /// The calling user's id.
    pub uid: u32,
    /// The calling user's name.
    pub user: String,
    /// How the role was settled.
    pub via: ObservedVia,
}

/// The requester. `job` and `harness` are the agent's own words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requester {
    /// Orchestrator or job.
    pub role: Role,
    /// The job name, as claimed.
    pub job: Option<String>,
    /// The harness, as claimed.
    pub harness: Option<String>,
    /// The grant the job already has, when a job asks for more.
    pub parent_grant: Option<String>,
    /// What the box observed, or `None` when it could observe nothing it trusts.
    pub observed: Option<Observed>,
}

/// What a `grant` request is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    /// The grant's id on this box.
    pub grant: String,
    /// The profile, if the grant names one.
    pub profile: Option<String>,
    /// The repositories.
    pub repos: Vec<String>,
    /// The grant's mode.
    pub mode: String,
    /// The idle lifetime.
    pub idle_ttl_ms: i64,
    /// The maximum lifetime; a decision may shorten it.
    pub max_ttl_ms: i64,
    /// The program and arguments a job says it needs the access for: the agent's words, see
    /// [`validate_command`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// The names of the scopes a decision may pick, only on a request from a job; see
    /// [`Subject::offers`]. Names of a later version are kept and mean nothing here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
    /// The longest life of the grant with [`Scope::Once`]. Present with `scopes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub once_ttl_ms: Option<i64>,
    /// Whether a decision may allow some of the capabilities only. Boxes from before contract
    /// 1.11 do not offer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<crate::Partial>,
}

/// The most entries of [`Subject::command`], the program included.
pub const MAX_COMMAND_ARGS: usize = 32;
/// The most characters of [`Subject::command`] in total, in Unicode scalar values.
pub const MAX_COMMAND_CHARS: usize = 2000;

/// Checks a command a job names. It is refused as it is, never shortened or cleaned.
///
/// # Errors
/// [`Refusal::Malformed`] when it names no program, has too many arguments or characters, or an
/// argument is not plain text on one line.
pub fn validate_command(command: &[String]) -> Result<(), Refusal> {
    let problem = if command.first().is_none_or(|program| is_blank(program)) {
        "names no program".to_owned()
    } else if command.len() > MAX_COMMAND_ARGS {
        format!("has more than {MAX_COMMAND_ARGS} arguments")
    } else if command.iter().map(|a| a.chars().count()).sum::<usize>() > MAX_COMMAND_CHARS {
        format!("is longer than {MAX_COMMAND_CHARS} characters")
    } else if !command.iter().all(|a| is_plain_line(a)) {
        "has a line break or another character that is not plain text".to_owned()
    } else {
        return Ok(());
    };
    Err(Refusal::Malformed(format!("`command` {problem}")))
}

impl Subject {
    /// Whether a decision may pick `scope`.
    #[must_use]
    pub fn offers(&self, scope: Scope) -> bool {
        self.scopes
            .iter()
            .flatten()
            .any(|name| name == scope.as_str())
    }

    fn validate(&self, from_job: bool) -> Result<(), Refusal> {
        if let Some(command) = &self.command {
            validate_command(command)?;
        }
        if self.scopes.is_some() != self.once_ttl_ms.is_some() {
            Err(Refusal::malformed("`scopes` and `once_ttl_ms` go together"))
        } else if self.once_ttl_ms.is_some_and(|ttl| ttl <= 0) {
            Err(Refusal::malformed("`once_ttl_ms` is not positive"))
        } else if self.scopes.is_some() && !from_job {
            Err(Refusal::malformed("`scopes` without a `parent_grant`"))
        } else {
            Ok(())
        }
    }
}

/// What policy says about one capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Granted without asking.
    Auto,
    /// An orchestrator or the owner approves it.
    Word,
    /// Needs an owner factor.
    Strong,
    /// Never granted.
    Deny,
}

/// What a capability allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// Read only.
    Read,
    /// Write.
    Write,
    /// Administration.
    Admin,
}

/// How much attention something needs, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Nothing special.
    Normal,
    /// Write access or a `word` verdict.
    Elevated,
    /// Admin access or a `strong` verdict.
    High,
}

/// The level of a risk line, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    /// For information.
    Info,
    /// Worth a look.
    Warn,
    /// Dangerous.
    Danger,
}

/// One capability in the prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    /// The canonical capability.
    pub capability: String,
    /// Its verdict.
    pub verdict: Verdict,
    /// The owner's labels.
    pub labels: Vec<String>,
    /// What it allows.
    pub access: Access,
    /// How much attention it needs.
    pub severity: Severity,
    /// The capability in plain words, written by cylinder; with `plugin`, the plugin's words behind
    /// [`WordsOf::prefix`], which cylinder writes.
    pub text: String,
    /// The installed plugin that stands behind the capability and wrote its words, since 1.13.
    /// Absent for cylinder's own capabilities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<WordsOf>,
}

/// The plugin whose words a capability's text holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WordsOf {
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
}

impl WordsOf {
    /// What the text of its capabilities starts with, so that also an app that does not know
    /// `plugin` shows whose words they are.
    #[must_use]
    pub fn prefix(&self) -> String {
        format!("Plugin {}: ", self.name)
    }
}

impl Capability {
    /// Whether the words are marked as those of the plugin that wrote them, if one did.
    fn is_marked(&self) -> bool {
        self.plugin.as_ref().is_none_or(|p| {
            !is_blank(&p.name)
                && !is_blank(&p.version)
                && self
                    .text
                    .strip_prefix(&p.prefix())
                    .is_some_and(|words| !is_blank(words))
        })
    }
}

/// One risk line, written by cylinder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Risk {
    /// Its level.
    pub level: RiskLevel,
    /// Its text.
    pub text: String,
}

/// The longest [`Explanation::what`], in Unicode scalar values.
pub const MAX_WHAT_CHARS: usize = 160;
/// The longest [`Explanation::why`], in Unicode scalar values.
pub const MAX_WHY_CHARS: usize = 400;

/// The agent's own words, untrusted: one line of plain text each, never blank.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Explanation {
    /// What the agent wants to do.
    pub what: String,
    /// Why it needs this access.
    pub why: String,
}

impl Explanation {
    /// Checks both parts.
    ///
    /// # Errors
    /// [`Refusal::Malformed`] when a part is blank, too long or not one line.
    pub fn validate(&self) -> Result<(), Refusal> {
        for (name, text, max) in [
            ("what", &self.what, MAX_WHAT_CHARS),
            ("why", &self.why, MAX_WHY_CHARS),
        ] {
            let problem = if is_blank(text) {
                "is blank".to_owned()
            } else if text.chars().count() > max {
                format!("is longer than {max} characters")
            } else if !is_plain_line(text) {
                "is not one line".to_owned()
            } else {
                continue;
            };
            return Err(Refusal::Malformed(format!(
                "`explanation.{name}` {problem}"
            )));
        }
        Ok(())
    }
}

/// What the owner reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    /// The highest severity of the capabilities.
    pub severity: Severity,
    /// The capabilities.
    pub capabilities: Vec<Capability>,
    /// The risk lines.
    pub risk: Vec<Risk>,
    /// The agent's explanation, always present.
    pub explanation: Explanation,
}

/// A request for an approval, made and signed by a box. Unknown fields are ignored when it is
/// read; they stay in the signed bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The version, 1.
    pub v: u64,
    /// `ar_…`.
    pub id: String,
    /// What is asked for.
    pub kind: Kind,
    /// The box that asks.
    #[serde(rename = "box")]
    pub box_name: String,
    /// What approving needs.
    pub tier: Tier,
    /// One line, written by cylinder.
    pub title: String,
    /// Who asks.
    pub requester: Requester,
    /// What the grant is.
    pub subject: Subject,
    /// What the owner reads.
    pub prompt: Prompt,
    /// When it was made.
    pub created_at: i64,
    /// Until when it can be decided.
    pub expires_at: i64,
    /// 32 hex characters.
    pub nonce: String,
    /// The roster version the box held.
    pub roster_version: u64,
    /// How long the box holds a device's decision before it counts, in [`HOLD_MS`]. Absent from a
    /// box that applies it at once, and from boxes before contract 1.14.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_ms: Option<i64>,
}

/// The shortest and the longest time a box holds a decision.
pub const HOLD_MS: std::ops::RangeInclusive<i64> = 1000..=30_000;

impl Request {
    /// What it asks for: the exact strings a decision may name.
    #[must_use]
    pub fn capabilities(&self) -> Vec<String> {
        let items = self.prompt.capabilities.iter();
        items.map(|c| c.capability.clone()).collect()
    }

    /// Whether a decision may allow only `allowed`.
    #[must_use]
    pub fn takes(&self, allowed: &[String]) -> bool {
        self.subject.partial.as_ref().is_some_and(|p| {
            crate::partial::check(&self.capabilities(), &p.required, allowed).is_ok()
        })
    }
}

impl Body for Request {
    const DOMAIN: Domain = Domain::Request;
    const PLAIN_TEXT: bool = true;

    fn known(raw: &Value) -> Result<(), Refusal> {
        match raw.get("kind") {
            Some(Value::String(kind)) if kind != "grant" => {
                Err(Refusal::Unsupported(format!("request kind {kind:?}")))
            }
            _ => Ok(()),
        }
    }

    fn validate(&self) -> Result<(), Refusal> {
        self.prompt.explanation.validate()?;
        self.subject
            .validate(self.requester.parent_grant.is_some())?;
        if !is_id("ar_", &self.id) {
            Err(Refusal::malformed("`id` is not a request id"))
        } else if self.box_name.is_empty() {
            Err(Refusal::malformed("`box` is empty"))
        } else if is_blank(&self.title)
            || self.prompt.capabilities.iter().any(|c| is_blank(&c.text))
        {
            Err(Refusal::malformed(
                "`title` or a capability's `text` is blank",
            ))
        } else if !self.prompt.capabilities.iter().all(Capability::is_marked) {
            Err(Refusal::malformed(
                "a capability's `text` does not say that it is its `plugin`'s",
            ))
        } else if !is_hex(&self.nonce, 32) {
            Err(Refusal::malformed("`nonce` is not 32 hex characters"))
        } else if self.created_at < 0 || self.expires_at <= self.created_at {
            Err(Refusal::malformed("`expires_at` is not after `created_at`"))
        } else if self.hold_ms.is_some_and(|ms| !HOLD_MS.contains(&ms)) {
            Err(Refusal::malformed("`hold_ms` is not 1000 to 30000"))
        } else if self
            .subject
            .partial
            .as_ref()
            .is_some_and(|p| !crate::partial::fits(p, &self.capabilities()))
        {
            Err(Refusal::malformed(
                "`partial.required` does not fit the capabilities",
            ))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn command_limits() {
        let words = |n: usize, text: &str| vec![text.to_owned(); n];
        validate_command(&words(MAX_COMMAND_ARGS, "a")).unwrap();
        validate_command(&["é".repeat(MAX_COMMAND_CHARS)]).unwrap();
        validate_command(&["printf".into(), String::new()]).unwrap();
        for bad in [
            vec![],
            vec!["\u{200b}".into(), "x".into()],
            words(MAX_COMMAND_ARGS + 1, "a"),
            words(2, &"x".repeat(MAX_COMMAND_CHARS / 2 + 1)),
            vec!["git".into(), "a\nb".into()],
            vec!["git".into(), "a\u{202e}b".into()],
        ] {
            assert_eq!(validate_command(&bad).unwrap_err().code(), "malformed");
        }
    }

    #[test]
    fn a_scope_of_a_later_version_is_not_offered() {
        let subject: Subject = serde_json::from_value(json!({
            "grant": "g_1", "profile": null, "repos": [], "mode": "user",
            "idle_ttl_ms": 1, "max_ttl_ms": 1,
            "scopes": ["once", "week"], "once_ttl_ms": 5,
        }))
        .unwrap();
        assert!(subject.offers(Scope::Once) && !subject.offers(Scope::Job));
    }
}
