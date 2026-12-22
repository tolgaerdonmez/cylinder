//! The command body (contract 4.3).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::is_id;
use crate::{Body, Domain, Refusal};

/// A command lives at most 24 hours.
pub const MAX_COMMAND_LIFETIME_MS: i64 = 24 * 60 * 60 * 1000;

/// What a command does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandKind {
    /// End a grant and every grant made from it.
    #[serde(rename = "grant.end")]
    GrantEnd,
}

/// A command from a device. Unknown fields refuse it.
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
    /// The grant on that box.
    pub grant: String,
    /// The device's id.
    pub device: String,
    /// When it was made.
    pub issued_at: i64,
    /// Until when it may be applied.
    pub expires_at: i64,
}

impl Body for Command {
    const DOMAIN: Domain = Domain::Command;
    const PLAIN_TEXT: bool = true;

    fn known(raw: &Value) -> Result<(), Refusal> {
        match raw.get("command") {
            Some(Value::String(name)) if name != "grant.end" => {
                Err(Refusal::Unsupported(format!("command {name:?}")))
            }
            _ => Ok(()),
        }
    }

    fn validate(&self) -> Result<(), Refusal> {
        if !is_id("cm_", &self.id) {
            return Err(Refusal::malformed("`id` is not a command id"));
        }
        let longest = self.issued_at.saturating_add(MAX_COMMAND_LIFETIME_MS);
        if self.issued_at < 0 || self.expires_at <= self.issued_at || self.expires_at > longest {
            return Err(Refusal::Time);
        }
        Ok(())
    }
}
