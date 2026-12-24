//! The command body (contract 4.3).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::{is_hex, is_id};
use crate::{Body, Domain, Refusal};

/// A command lives at most 24 hours.
pub const MAX_COMMAND_LIFETIME_MS: i64 = 24 * 60 * 60 * 1000;
/// The shortest and the longest time a [`CommandKind::DecisionHold`] may name.
pub const HOLD_COMMAND_MS: std::ops::RangeInclusive<i64> = 1000..=120_000;

/// What a command does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandKind {
    /// End a grant and every grant made from it.
    #[serde(rename = "grant.end")]
    GrantEnd,
    /// Take a held decision back (since 1.14).
    #[serde(rename = "decision.undo")]
    DecisionUndo,
    /// Keep a held denial longer (since 1.14).
    #[serde(rename = "decision.hold")]
    DecisionHold,
}

impl CommandKind {
    /// The kind with this name.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "grant.end" => Some(Self::GrantEnd),
            "decision.undo" => Some(Self::DecisionUndo),
            "decision.hold" => Some(Self::DecisionHold),
            _ => None,
        }
    }

    /// Whether it is about a held decision and not about a grant.
    #[must_use]
    pub fn is_about_a_decision(self) -> bool {
        self != Self::GrantEnd
    }
}

/// A command from a device. Unknown fields refuse it, and so does a field that belongs to
/// another kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// The version, 1.
    pub v: u64,
    /// `cm_…`; a box applies each id once.
    pub id: String,
    /// What to do.
    pub command: CommandKind,
    /// The box it is for.
    #[serde(rename = "box")]
    pub box_name: String,
    /// The grant on that box, for [`CommandKind::GrantEnd`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    /// The request whose decision is meant, for the other kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// The digest of the decision that is meant, with `request`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    /// How long after it was taken the denial is held, for [`CommandKind::DecisionHold`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_ms: Option<i64>,
    /// The device's id.
    pub device: String,
    /// When it was made.
    pub issued_at: i64,
    /// Until when it may be applied.
    pub expires_at: i64,
}

impl Command {
    /// The request and the digest of the decision it is about, for a command about a decision.
    #[must_use]
    pub fn about_decision(&self) -> Option<(&str, &str)> {
        self.request.as_deref().zip(self.decision.as_deref())
    }

    fn fields(&self) -> Result<(), Refusal> {
        let has = [
            self.grant.is_some(),
            self.request.is_some(),
            self.decision.is_some(),
            self.hold_ms.is_some(),
        ];
        let fits = match self.command {
            CommandKind::GrantEnd => has == [true, false, false, false],
            CommandKind::DecisionUndo => has == [false, true, true, false],
            CommandKind::DecisionHold => has == [false, true, true, true],
        };
        if !fits {
            return Err(Refusal::malformed(
                "a field is missing or belongs to another command",
            ));
        }
        if self.request.as_ref().is_some_and(|id| !is_id("ar_", id)) {
            return Err(Refusal::malformed("`request` is not a request id"));
        }
        let is_digest = |d: &String| d.strip_prefix("sha256:").is_some_and(|h| is_hex(h, 64));
        if !self.decision.as_ref().is_none_or(is_digest) {
            return Err(Refusal::malformed("`decision` is not a digest"));
        }
        if self
            .hold_ms
            .is_some_and(|ms| !HOLD_COMMAND_MS.contains(&ms))
        {
            return Err(Refusal::malformed("`hold_ms` is not 1000 to 120000"));
        }
        Ok(())
    }
}

impl Body for Command {
    const DOMAIN: Domain = Domain::Command;
    const PLAIN_TEXT: bool = true;

    fn known(raw: &Value) -> Result<(), Refusal> {
        match raw.get("command") {
            Some(Value::String(name)) if CommandKind::named(name).is_none() => {
                Err(Refusal::Unsupported(format!("command {name:?}")))
            }
            _ => Ok(()),
        }
    }

    fn validate(&self) -> Result<(), Refusal> {
        if !is_id("cm_", &self.id) {
            return Err(Refusal::malformed("`id` is not a command id"));
        }
        self.fields()?;
        let longest = self.issued_at.saturating_add(MAX_COMMAND_LIFETIME_MS);
        if self.issued_at < 0 || self.expires_at <= self.issued_at || self.expires_at > longest {
            return Err(Refusal::Time);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(body: &Value) -> Result<Command, Refusal> {
        Command::parse(body.to_string().as_bytes())
    }

    fn undo() -> Value {
        json!({
            "v": 1, "id": "cm_1", "command": "decision.undo", "box": "devbox", "request": "ar_1",
            "decision": format!("sha256:{}", "0a".repeat(32)), "device": "dv_1",
            "issued_at": 1, "expires_at": 2,
        })
    }

    #[test]
    fn each_kind_has_its_own_fields() {
        let mut end = undo();
        end["command"] = "grant.end".into();
        end["grant"] = "g_1".into();
        end["request"] = Value::Null;
        end["decision"] = Value::Null;
        let mut hold = undo();
        hold["command"] = "decision.hold".into();
        hold["hold_ms"] = 120_000.into();
        for good in [&end, &undo(), &hold] {
            let read = read(good).unwrap();
            assert_eq!(
                read.command.is_about_a_decision(),
                read.about_decision().is_some()
            );
        }
        for (body, field, value) in [
            (&end, "request", json!("ar_1")),
            (&end, "decision", undo()["decision"].clone()),
            (&end, "hold_ms", json!(1000)),
            (&end, "grant", Value::Null),
            (&undo(), "grant", json!("g_1")),
            (&undo(), "hold_ms", json!(1000)),
            (&undo(), "request", Value::Null),
            (&undo(), "request", json!("g_1")),
            (&undo(), "decision", Value::Null),
            (&undo(), "decision", json!("0a".repeat(32))),
            (
                &undo(),
                "decision",
                json!(format!("sha256:{}", "0A".repeat(32))),
            ),
            (&hold, "grant", json!("g_1")),
            (&hold, "hold_ms", Value::Null),
            (&hold, "hold_ms", json!(999)),
            (&hold, "hold_ms", json!(120_001)),
            (&hold, "decision", Value::Null),
        ] {
            let mut bad = body.clone();
            bad[field] = value;
            assert_eq!(read(&bad).unwrap_err().code(), "malformed", "{bad}");
        }
    }

    #[test]
    fn an_absent_field_is_not_written() {
        let read = read(&undo()).unwrap();
        let mut written = serde_json::to_value(&read).unwrap();
        assert_eq!(written, undo());
        written["later"] = 1.into();
        let refused = Command::parse(written.to_string().as_bytes()).unwrap_err();
        assert_eq!(refused.code(), "malformed");
    }
}
