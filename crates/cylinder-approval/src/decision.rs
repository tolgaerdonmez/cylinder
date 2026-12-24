//! The decision body (contract 4.2).

use serde::{Deserialize, Serialize};

use crate::keys::is_id;
use crate::{Body, Domain, Refusal};

/// The `device` of a decision signed by the owner key.
pub const OWNER_DEVICE: &str = "owner";
/// The longest note, in Unicode scalar values.
pub const MAX_NOTE_CHARS: usize = 200;
/// The smallest `constraints.max_ttl_ms`: five minutes.
pub const MIN_TTL_CONSTRAINT_MS: i64 = 300_000;

/// What was decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verb {
    /// Yes.
    Approve,
    /// No.
    Deny,
}

/// What an approval of a job's request covers (contract 1.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// One run: the grant ends with it.
    Once,
    /// Until the job's own grant ends.
    Job,
}

impl Scope {
    /// The name on the wire.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Job => "job",
        }
    }
}

/// How an approval narrows the request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Constraints {
    /// A shorter maximum lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ttl_ms: Option<i64>,
    /// One of the scopes the request offers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// The capabilities that are allowed, exact strings of the request; the others are refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
}

/// A decision about one request. Unknown fields refuse it. An optional field that is `null`
/// counts as absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    /// The version, 1.
    pub v: u64,
    /// The request's id.
    pub request: String,
    /// The digest of the request bytes the owner saw.
    pub request_digest: String,
    /// The box that asked.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Yes or no.
    pub decision: Verb,
    /// The device's id, or [`OWNER_DEVICE`].
    pub device: String,
    /// When it was decided, by the device's clock.
    pub decided_at: i64,
    /// Only with `approve`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraints: Option<Constraints>,
    /// One line for the requester.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Decision {
    /// The shorter maximum lifetime, if the decision sets one.
    #[must_use]
    pub fn max_ttl_ms(&self) -> Option<i64> {
        self.constraints.as_ref().and_then(|c| c.max_ttl_ms)
    }

    /// The scope the decision names. None on a request that offers scopes counts as
    /// [`Scope::Once`].
    #[must_use]
    pub fn scope(&self) -> Option<Scope> {
        self.constraints.as_ref().and_then(|c| c.scope)
    }

    /// Whether it may take the place of `held`, a decision the box holds for the same request:
    /// only a denial after a denial of the same device, and only a later one, so that an older one
    /// that is handed over again changes nothing (contract 4.2).
    #[must_use]
    pub fn follows(&self, held: &Self) -> bool {
        self.decision == Verb::Deny
            && held.decision == Verb::Deny
            && self.device == held.device
            && self.device != OWNER_DEVICE
            && self.decided_at > held.decided_at
    }

    /// The capabilities the decision allows; none means all of them.
    #[must_use]
    pub fn capabilities(&self) -> Option<&[String]> {
        self.constraints.as_ref()?.capabilities.as_deref()
    }
}

impl Body for Decision {
    const DOMAIN: Domain = Domain::Decision;
    const PLAIN_TEXT: bool = true;

    fn validate(&self) -> Result<(), Refusal> {
        if !is_id("ar_", &self.request) {
            return Err(Refusal::malformed("`request` is not a request id"));
        }
        if let Some(note) = &self.note
            && note.chars().count() > MAX_NOTE_CHARS
        {
            return Err(Refusal::malformed("`note` is longer than 200 characters"));
        }
        if self.decision == Verb::Deny && self.constraints.is_some() {
            return Err(Refusal::Constraints);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_scope_round_trips() {
        for (scope, name) in [(Scope::Once, "once"), (Scope::Job, "job")] {
            let constraints = Constraints {
                scope: Some(scope),
                ..Constraints::default()
            };
            let value = serde_json::to_value(&constraints).unwrap();
            assert_eq!(value, json!({ "scope": name }));
            assert_eq!(scope.as_str(), name);
            assert_eq!(
                serde_json::from_value::<Constraints>(value).unwrap(),
                constraints
            );
        }
        // Null is absent, and absent is not written.
        let none: Constraints = serde_json::from_value(json!({ "scope": null })).unwrap();
        assert_eq!(none, Constraints::default());
        assert_eq!(serde_json::to_value(none).unwrap(), json!({}));
    }

    #[test]
    fn an_unknown_scope_is_refused() {
        for bad in [json!("all"), json!("Once"), json!(["once"]), json!(1)] {
            assert!(serde_json::from_value::<Constraints>(json!({ "scope": bad })).is_err());
        }
    }
}
