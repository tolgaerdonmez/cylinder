//! The request body (contract 4.1).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::{is_blank, is_hex, is_id, is_plain_line};
use crate::{Body, Domain, Refusal};

/// What approving needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// The owner's word.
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
}

/// What policy says about one capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Granted without asking.
    Auto,
    /// Needs the owner's word.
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
    /// The capability in plain words, written by cylinder.
    pub text: String,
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
}

impl Body for Request {
    const DOMAIN: Domain = Domain::Request;

    fn known(raw: &Value) -> Result<(), Refusal> {
        match raw.get("kind") {
            Some(Value::String(kind)) if kind != "grant" => {
                Err(Refusal::Unsupported(format!("request kind {kind:?}")))
            }
            _ => Ok(()),
        }
    }

    fn validate(&self) -> Result<(), Refusal> {
        let plain = |text: &str| !is_blank(text) && is_plain_line(text);
        self.prompt.explanation.validate()?;
        if !is_id("ar_", &self.id) {
            Err(Refusal::malformed("`id` is not a request id"))
        } else if self.box_name.is_empty() || !is_plain_line(&self.box_name) {
            Err(Refusal::malformed("`box` is empty or not one line"))
        } else if ![&self.requester.job, &self.requester.harness]
            .into_iter()
            .flatten()
            .all(|text| is_plain_line(text))
        {
            Err(Refusal::malformed(
                "`job` or `harness` is not one plain line",
            ))
        } else if !plain(&self.title) || !self.prompt.capabilities.iter().all(|c| plain(&c.text)) {
            Err(Refusal::malformed(
                "`title` or a capability's `text` is blank or not one line",
            ))
        } else if !is_hex(&self.nonce, 32) {
            Err(Refusal::malformed("`nonce` is not 32 hex characters"))
        } else if self.created_at < 0 || self.expires_at <= self.created_at {
            Err(Refusal::malformed("`expires_at` is not after `created_at`"))
        } else {
            Ok(())
        }
    }
}
