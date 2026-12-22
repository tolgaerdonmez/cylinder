//! Policy verdicts.

use serde::{Deserialize, Serialize};

/// How a capability may be granted, from least to most strict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// The orchestrator grants it; nobody is asked.
    Auto,
    /// The orchestrator's level: it decides in its own name, with a reason that is recorded.
    /// The owner may decide first.
    Word,
    /// Only the owner: needs a factor the orchestrator cannot produce.
    Strong,
    /// Never granted.
    Deny,
}

impl Verdict {
    /// The stricter of two verdicts.
    #[must_use]
    pub fn stricter(self, other: Self) -> Self {
        self.max(other)
    }
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Auto => "auto",
            Self::Word => "word",
            Self::Strong => "strong",
            Self::Deny => "deny",
        })
    }
}
