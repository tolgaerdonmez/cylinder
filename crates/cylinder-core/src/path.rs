//! Fixed roots, validated names, and the check that keeps filesystem targets out of journal rows.
//!
//! A compensator must never take a target from a journal row: rows may be forged by anyone who can
//! write the database. Targets come from the host's fixed [`Roots`] joined with a validated
//! [`Name`] derived from the durable fiber's record.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Why a value was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refusal(pub String);

fn check_str(s: &str) -> Result<(), Refusal> {
    if s.starts_with('/') || s.starts_with('\\') {
        return Err(Refusal(format!("absolute path `{s}`")));
    }
    if s.starts_with('~') {
        return Err(Refusal(format!("home-relative path `{s}`")));
    }
    if s.contains('$') {
        return Err(Refusal(format!("expansion in `{s}`")));
    }
    if s.contains('\0') {
        return Err(Refusal("NUL byte".to_owned()));
    }
    if s.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(Refusal(format!("parent segment in `{s}`")));
    }
    Ok(())
}

/// Refuses any string in `value` that looks like a filesystem target or an expansion: absolute
/// paths, `~`, `$`, NUL bytes and `..` segments. Applied to every journal payload, handle and fiber
/// record, on write and again before a compensator sees it.
///
/// # Errors
///
/// The first offending string.
pub fn check_untrusted(value: &serde_json::Value) -> Result<(), Refusal> {
    match value {
        serde_json::Value::String(s) => check_str(s),
        serde_json::Value::Array(items) => items.iter().try_for_each(check_untrusted),
        serde_json::Value::Object(map) => map.iter().try_for_each(|(k, v)| {
            check_str(k)?;
            check_untrusted(v)
        }),
        _ => Ok(()),
    }
}

/// A single path component: `[A-Za-z0-9._-]`, not `.` or `..`, at most 128 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Name(String);

impl Name {
    /// Validates `s` as a name.
    ///
    /// # Errors
    ///
    /// When `s` is empty, too long, `.`/`..` or contains another character.
    pub fn new(s: &str) -> Result<Self, Refusal> {
        let ok = !s.is_empty()
            && s.len() <= 128
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if ok {
            Ok(Self(s.to_owned()))
        } else {
            Err(Refusal(format!("invalid name `{s}`")))
        }
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Name {
    type Error = Refusal;
    fn try_from(s: String) -> Result<Self, Refusal> {
        Self::new(&s)
    }
}

impl From<Name> for String {
    fn from(n: Name) -> Self {
        n.0
    }
}

/// Fixed directories owned by the host, by role (for example `workspaces`).
#[derive(Debug, Clone, Default)]
pub struct Roots {
    roots: BTreeMap<String, PathBuf>,
}

impl Roots {
    /// No roots.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the root `role` at the absolute directory `dir`.
    ///
    /// # Panics
    ///
    /// When `dir` is relative: roots are host constants, never derived from input.
    #[must_use]
    pub fn with(mut self, role: &str, dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        assert!(dir.is_absolute(), "root `{role}` must be absolute");
        self.roots.insert(role.to_owned(), dir);
        self
    }

    /// Every `(role, directory)`, in role order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.roots.iter().map(|(k, v)| (k.as_str(), v.as_path()))
    }

    /// The root directory for `role`.
    #[must_use]
    pub fn get(&self, role: &str) -> Option<&Path> {
        self.roots.get(role).map(PathBuf::as_path)
    }

    /// `root/name`, refusing an unknown role or a `name` that is a symlink.
    ///
    /// # Errors
    ///
    /// An unknown role, or a symlink at the target.
    pub fn join(&self, role: &str, name: &Name) -> Result<PathBuf, Refusal> {
        let root = self
            .get(role)
            .ok_or_else(|| Refusal(format!("unknown root `{role}`")))?;
        let path = root.join(name.as_str());
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(Refusal(format!("`{}` is a symlink", path.display())));
        }
        Ok(path)
    }
}
