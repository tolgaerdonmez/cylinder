//! Capability strings: `provider:resource#access`.
//!
//! Parsed by the kernel before policy or any plugin sees them, so a hostile resource never
//! reaches plugin code.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The longest resource the kernel accepts.
pub const MAX_RESOURCE: usize = 256;

/// A parsed capability.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Capability {
    provider: String,
    resource: String,
    access: String,
}

/// Why a capability string was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid capability `{input}`: {reason}")]
pub struct CapabilityError {
    /// The rejected input (truncated).
    pub input: String,
    /// What is wrong.
    pub reason: &'static str,
}

fn word(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Capability {
    /// Parses `provider:resource#access`.
    ///
    /// Provider: `[a-z0-9-]+`. Resource: 1 to 256 of `[A-Za-z0-9._/-]`. Access: `[a-z0-9-]+`,
    /// optionally `=` and another such word (`contents=write`).
    ///
    /// # Errors
    ///
    /// A [`CapabilityError`] naming the first problem.
    pub fn parse(input: &str) -> Result<Self, CapabilityError> {
        let err = |reason| CapabilityError {
            input: input.chars().take(80).collect(),
            reason,
        };
        let (provider, rest) = input.split_once(':').ok_or_else(|| err("missing `:`"))?;
        let (resource, access) = rest.rsplit_once('#').ok_or_else(|| err("missing `#`"))?;
        if !word(provider) {
            return Err(err("provider must be [a-z0-9-]+"));
        }
        if resource.is_empty() || resource.len() > MAX_RESOURCE {
            return Err(err("resource must be 1 to 256 characters"));
        }
        if !resource
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
        {
            return Err(err("resource must be [A-Za-z0-9._/-]"));
        }
        let access_ok = match access.split_once('=') {
            Some((name, value)) => word(name) && word(value),
            None => word(access),
        };
        if !access_ok {
            return Err(err("access must be [a-z0-9-]+ or name=value"));
        }
        Ok(Self {
            provider: provider.to_owned(),
            resource: resource.to_owned(),
            access: access.to_owned(),
        })
    }

    /// The provider, such as `github`.
    #[must_use]
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// The resource, such as `acme/app`.
    #[must_use]
    pub fn resource(&self) -> &str {
        &self.resource
    }

    /// The access, such as `contents=write`.
    #[must_use]
    pub fn access(&self) -> &str {
        &self.access
    }

    /// The resource's first path segment (for `github:acme/app#…`, `acme`).
    #[must_use]
    pub fn account(&self) -> &str {
        self.resource.split('/').next().unwrap_or_default()
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}#{}", self.provider, self.resource, self.access)
    }
}

/// On the wire a capability is its canonical string; reading one parses it again, so a value from
/// a plugin is checked like any other input.
impl Serialize for Capability {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Capability {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}
