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

/// The canonical form of a GitHub name, `owner` or `owner/name` with an optional rest: GitHub
/// does not tell `Acme/App` from `acme/app`, nor `acme/app.git` from `acme/app`.
fn github_name(resource: &str) -> Result<String, &'static str> {
    let mut parts: Vec<String> = resource.split('/').map(str::to_ascii_lowercase).collect();
    if let Some(name) = parts.get_mut(1) {
        *name = without_git(name).to_owned();
    }
    if parts.iter().any(|p| matches!(p.as_str(), "" | "." | "..")) {
        return Err("a GitHub resource must be owner or owner/name");
    }
    if parts.get(1).is_some_and(|name| without_git(name) != name) {
        return Err("a repository name cannot end in .git");
    }
    Ok(parts.join("/"))
}

/// `name` without one trailing `.git`, in any case: how git addresses a repository.
#[must_use]
pub fn without_git(name: &str) -> &str {
    name.len()
        .checked_sub(4)
        .filter(|i| name.is_char_boundary(*i) && name[*i..].eq_ignore_ascii_case(".git"))
        .map_or(name, |i| &name[..i])
}

impl Capability {
    /// Parses `provider:resource#access`.
    ///
    /// Provider: `[a-z0-9-]+`. Resource: 1 to 256 of `[A-Za-z0-9._/-]`. Access: `[a-z0-9-]+`,
    /// optionally `=` and another such word (`contents=write`).
    ///
    /// The result is canonical: a `github:` or `policy:` resource is in lower case and without a
    /// trailing `.git`, whoever wrote it how. A `secret:` resource keeps its spelling, since its
    /// file and key are told apart by case; only `.git` after the project is dropped. Rules
    /// compare names as GitHub does ([`super::rules::matches`]).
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
        let resource = match provider {
            "github" | "policy" => github_name(resource).map_err(err)?,
            "secret" => {
                let mut parts: Vec<&str> = resource.split('/').collect();
                if let Some(name) = parts.get_mut(1) {
                    *name = without_git(name);
                }
                if parts.iter().any(|p| matches!(*p, "" | "." | "..")) {
                    return Err(err("a secret resource must not have empty or dot segments"));
                }
                parts.join("/")
            }
            _ => resource.to_owned(),
        };
        Ok(Self {
            provider: provider.to_owned(),
            resource,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_has_one_spelling() {
        for spelling in ["acme/lib", "Acme/Lib", "ACME/LIB.git", "acme/lib.GIT"] {
            let c = Capability::parse(&format!("github:{spelling}#contents=read")).unwrap();
            assert_eq!(c.to_string(), "github:acme/lib#contents=read");
        }
        let c = Capability::parse("policy:Acme/Lib#accept").unwrap();
        assert_eq!(c.resource(), "acme/lib");
        let c = Capability::parse("secret:Acme/Ops.git/Agent/Key#read").unwrap();
        assert_eq!(c.resource(), "Acme/Ops/Agent/Key");
        let c = Capability::parse("deploy:Web#run").unwrap();
        assert_eq!(c.resource(), "Web");
    }

    #[test]
    fn what_has_no_canonical_form_is_refused() {
        for bad in [
            "github:acme/lib/#contents=read",
            "github:/acme/lib#contents=read",
            "github:acme//lib#contents=read",
            "github:acme/./lib#contents=read",
            "github:acme/../lib#contents=read",
            "github:acme/lib.git.git#contents=read",
            "github:acme/.git#contents=read",
            "github:acme/%6cib#contents=read",
            "github:acme/l\u{131}b#contents=read",
            "github:\u{212a}acme/lib#contents=read",
            "secret:acme/ops//key#read",
            "secret:acme/ops/../key#read",
        ] {
            assert!(Capability::parse(bad).is_err(), "{bad}");
        }
    }
}
